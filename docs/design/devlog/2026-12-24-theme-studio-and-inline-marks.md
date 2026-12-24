# Theme Studio and inline marks on Web and Desktop

## Goal
A person can restyle GOAT from Settings > Appearance with live colors, CSS, JSON, a background image and their own sidebar
row arrangement, and point at any part of the window to find what styles it. An answer can mark its key phrases, and the
active theme decides how a mark looks. A window that never opens the studio loads nothing new.

## Baseline & Audit Evidence
Baseline: `origin/goat2` at `5e107bed94` (2026-12-24). Observed with `node apps/web/scripts/check-entry-bundle.mjs`:
entry JS 4,642,612 B raw and 1,387,157 B gzip. First frame of "threads" 2,909,331 B gzip (ceiling 2,934,000), "bots"
2,554,814 B, "bots with a worker panel" 2,567,059 B.

- Observed: VS Code theme import, Open VSX search, the closed shadow root review bar, safe mode and theme history exist
  (`apps/web/src/ThemeImportRow.tsx`, `ThemeSearchRow.tsx`, `appearance/AppearanceGuard.tsx`). The studio reuses them.
- Observed: the client CSS check accepts colors on 26 selectors only and 20,000 characters
  (`apps/web/src/lib/themeCssSanitizer.ts`). The host check is separate and stricter in other places.
- Observed: `update_appearance` takes theme mode, palette, custom themes and a theme action. It has no person-owned layout.
- Observed: the directive parser accepts only named directives, and the chat sanitizer drops the `mark` element.

## Decisions
- (lane) Marks are found by one scanner, `packages/goat2-client/src/shared/inlineMarkText.ts`, a port of the host's
  (`crates/goat2-contracts/src/inline_marks/parse.rs`). Drawing, streaming, copy, find and previews all use it, and it passes
  the 80 texts of the shared vectors. The first version read marks with the directive parser and two more readers. It
  differed from the host on edge cases and lost words after braces that never close, which the vectors showed.
- (lane) Marks are wrapped while the text is parsed, before other plugins split it into links and paths. A bare address ends
  where mark syntax starts, which needs a wrapper around the GFM autolink constructs.
- (lane) The routine strings left the entry for their own lazy group. The scanner had put the entry 1,211 B gzip over
  `goat2`. The goal banner took "Pause" and "Resume" from routines and now uses `thread.persistence.*`. Only the Korean
  "Resume" reads differently (재개).
- (lane) While a message streams, the text after the last unfinished `:mark` opener is shown without its syntax. A finished
  message is never altered.
- (lane) Mark styles are read from attributes and variables on the document root, set by a module in the Markdown chunk.
  Nothing in the entry reads them.
- (lane) The studio is a non-modal panel in its own React root, loaded by one dynamic import from the Appearance page. It
  stays open while the person moves between screens, which the inspector needs.
- (lane) Every change previews at once in this window only. Save asks for Keep within 15 seconds in a closed shadow root, the
  same protection an agent change has, and writes to the host only after Keep. No answer means Undo. The draft stays in
  the panel. An agent's open question ends the studio's own.
- (lane) `band` tints the whole block and has no one-sided bar (DESIGN.md INV-02). Theme CSS can draw one on
  `[data-has-mark-rank]`.
- (lane) Theme CSS never applies to Send, Stop, any request that waits for an answer, the studio or the reset button
  (`apps/web/src/lib/themeCssSelectors.ts`, `THEME_PROTECTED_PARTS`). They follow the theme's color roles only. Wide shadows
  and outlines show on popups only, borders stop at 4 px, and no variable may stand in for a limited length.
- (lane) A theme with colors for one mode can be saved only while that mode is on screen.
- (lane) Sidebar row changes save at once, without Keep. The panel says so.
- (lane) An older host is sent only CSS it is known to take. Other parts stay on the device, and go to the host with the
  first save after it is updated.
- (lane) The status and the hover actions of a sidebar row always end its first line, outside the arrangement.
- (lane) While a theme has an image, the full-page canvas layers turn transparent. Cards, messages and the composer stay
  opaque.
- (lane) A host that does not take a field keeps the theme without that field, and the panel says what stays on this device.
- (lane) Every documented CSS hook is one entry in `packages/shared/src/themeCssHooks.ts`. A test finds each in live source.

## Wire contract (agreed on the shared board with the Rust and mobile lanes)
- `:mark[text]{rank=1|2|3 tone=neutral|good|warn|danger}`, rank 2 and neutral by default.
- Theme record `marks` { shape, intensity, ranks, tones }, `backgroundImage`, and `layout.sidebarRowSlots`.
- Host CSS limit 100 KB, with remote loading refused.
All decoding sits in one module per field, so a different name changes one file.

## Work slices
1. Shared: `inlineMarks.ts`, directive support, copy and find, `themeCssHooks.ts` with its source test.
2. Web marks: streaming holdback, `mark` renderer, block attribute, clipboard, styles, forced colors, screen reader text.
3. Theme data: lenient read and write of the new fields, CSS guard, background variable.
4. Studio: panel, colors, marks, CSS editor, JSON editor, inspector, background, sidebar rows, trial bar.
5. Nine languages, browser and Playwright tests in Light and Dark, entry check, final review, PR.

## Active Branches/SHAs
| Branch | Owner (lane/thread) | Scope | Tip or landed SHA (date) |
|---|---|---|---|
| `feat/t3plus-web-theme-studio-and-marks` | Theme Studio web lane | Web, shared TypeScript | see the PR |

## Audits
- Plan audit (Opus 5.6, high), before the studio was built: 3 P0 and 6 or more P1. All three P0 changed the design. Theme CSS
  may name documented hooks only and set no property that hides or moves a control. An older host never receives CSS it
  would refuse. Image bytes stay out of theme records and local storage.
- Final review (Opus 5.6, high): 0 P0 and 7 P1 at `1cc96888f6`. It was repeated on each fix, found four more P1 on the way, and
  ended at `8c2928f261` with 0 P0 and 0 P1. Most of the later findings were ways for theme CSS to cover, blank or push away
  a control, which is why those controls are now out of its reach altogether.
- Review of the shared scanner at `629d5cea44`: 0 P0 and 1 P1. A bare address at the end of a mark took the closing syntax
  into its link. Marks around file paths and in widely indented list items were lost too. All three are fixed, with cases in
  `apps/web/src/appearance/inlineMarkVectors.test.tsx`.
- Review of the fixes at `d8d44b3332`: 0 P0 and 0 P1. Its one P2, a widely indented list item that starts with a mark, is fixed
  after it.
- Found by looking at screenshots: the image was covered by the page canvas, and item names in the Sidebar tab were cut to
  one letter. Found by a test: an early version of the shadow rule never finished.

## Verification Proofs
Bundle, both measured with `node apps/web/scripts/check-entry-bundle.mjs`:

| | `goat2` at `b27963d2f4` | this branch | change |
|---|---|---|---|
| Entry, raw | 4,642,612 B | 4,608,265 B | -34,347 B |
| Entry, gzip | 1,387,161 B | 1,379,614 B | -7,547 B |
| First frame of a thread, gzip | 2,909,379 B | 2,904,900 B | -4,479 B |
| First frame of a bot, gzip | 2,554,839 B | 2,549,659 B | -5,180 B |

The Appearance and routine strings moved out of the entry, which is more than what draws marks in answers adds. No studio module is requested before the studio opens (`apps/web/e2e/theme-studio.spec.ts`).

- `apps/web/e2e/theme-studio.spec.ts`: 8 of 8, in Light and Dark.
- `apps/web/src/appearance/studio/themeStudio.browser.test.tsx`: older host, image kept on the device, failed upload, no
  answer, an agent's question, JSON, hostile CSS.
- `apps/web/src/appearance/themeCssHooks.test.ts`: every documented hook and protected part is written by a shipped component.
- Known failures on plain `goat2` too: three cases in `appearance-modes.spec.ts` and `appearance-prompt-design.spec.ts` expect
  colors from before #6241.

NOT RUN: the studio against the new Rust host, whose branch was not published yet. Its routes were faked.
NOT RUN: a real hosted web session, a screen reader, Windows, and the packaged Desktop app.

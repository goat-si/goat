# Mobile Markdown and native math

## Gate D-1 · audit on e3f1ed6b16

Scope is apps/mobile. Findings below come from source inspection on 2026-12-15.
The native module directory is modules/goat-thread-feed. The Gradle project has a different name.
The v1 renderer (origin/dev bd37d35b33, apps/mobile/src/native/EnrichedMarkdownText.tsx:73,353)
already uses enriched-markdown. Reuse its native KaTeX-compatible RaTeX engine and fonts.
There is no corresponding v1 GOAT 2 feed implementation to lift.

| Surface (paths under apps/mobile) | Actual path and gaps |
| --- | --- |
| Thread and Bot native user, assistant and expanded reasoning | modules/goat-thread-feed/ios/FeedMarkdown.swift:174,276 and Android FeedMarkdown.kt:433 index some math as opaque but emit literal source. Marker shortcuts miss bare formulas. Neither renderer has a formula run. This subset has paragraphs, ATX headings, quotes, flat lists, rules, code and links. Pipe tables remain lines with pipes, nested lists flatten, image runs are labels, raw HTML, footnotes, task boxes, setext headings and reference links lack full GFM presentation. No inline selection on iOS (FeedMarkdownView.swift:173). |
| Bot eligibility, tables, details and artifacts | src/features/goat-bot/goatBotNativeRowMapper.ts:76,405 checks the live tail for tables, media and live visuals. Preserve that check. Math alone stays native. GoatBotTableCard delegates cells to Markdown and copies TSV. GoatBotMarkdown.tsx:284 covers fallback replies, tasks, timeline, MobileBotPeek and ArtifactsBrowser.tsx:682. Other artifact types have separate viewers. |
| RN thread and reading sheets | thread-feed/renderMessageEntry.tsx → LiveAssistantMarkdownContent → AssistantMarkdownBlocks, user messages, pending inputs, plans, remote reports and AssistantReader.tsx:16 converge on SelectableMarkdownText. streamingMarkdownChunks.ts:99 tracks dollar display boundaries only. Chunk boundaries in bracket displays need protection. |
| Document and review viewers | FileMarkdownPreview.tsx:245 (workspace, attachments), AttachmentDocumentBody, NoteRouteScreen, ReviewCommentCard and PullRequestMarkdown.tsx:262 (description, timeline, discussion, guide and excerpts) share that same renderer. |
| Shared viewer | src/native/EnrichedMarkdownText.tsx:70,352 supports four delimiters and explicit math fences. AppearancePreferencesProvider.tsx:326 opts out by default. Blindly enabling dollar parsing risks pairing prices, environment variables and skills. Ordinary code must stay opaque. The JS startup redirect in src/lib/markdownMathDeferred.ts:1 must stay lazy. |
| Source and summaries | MemoryV2Screen.tsx:410 and its file controls, Bot plain previews, activity labels, tool output and code/diffs are source or plain text. Notes live editing uses CodeMirror decorations (note-editor-live-preview.ts:138), without typeset math. Keep these editing and summary semantics. |

## C4 design and acceptance

- Default on, honor stored false, propagate through the existing native theme. No wire or RowBatch changes. Use the existing enriched renderer for viewers with a four-delimiter display transformation as specified below. Preserve authored code, links, copy and the explicit math-fence option. Do not import remark or JS KaTeX into startup or feed paths.
- Extend the existing Swift/Kotlin opaque-span index and marker scan in place. Emit only closed nonempty pairs with matching widths, single-dollar flanking and code/escape precedence. Reject cross-code, currency and sigil lookalikes. Keep original delimiters for fallback, accessibility and row copy. Preserve Korean text verbatim. Limit expression size. Incomplete tokens stay source until closed. No second document parse, new bridge payload, JS typesetting or wholesale list replacement.
- Follow 96445c54a5 (#6044), 322c3d3485 (#6040) and c9d584c330 (#5958). Reuse block views, iOS FeedMarkdownRenderCache (128 rows), Android per-row MarkdownCache and separate styled-text cache (256K characters, GoatThreadFeedView.kt:37) and stable prefix/tail updates. Keep plain text on the original allocation shortcut. No math queues, spans or bitmap work for plain rows.
- Use the existing RaTeX iOS pod bridge and Android 0.1.15 library on one bounded worker per platform. Only visible drawing requests work. Coalesce equal requests, cap pending work and bitmap bytes, cache width, height, baseline and pixels by TeX, mode, available width, scaled font and resolved ink/theme. Cache failures too. Keep caches independent of view lifetimes.
- Reserve deterministic metrics before measurement. Use NSTextAttachment and ReplacementSpan inside recycled text blocks, with horizontal overflow for long standalone displays. Paint into the same bounds after completion. No post-render height mutation. Guard redraws with live row identity, content version and attachment/binding identity, never store a cell in the cache. Invalid formulas keep readable source. No WebViews or external requests.
- RED first with native shared fixtures, Kotlin JUnit, viewer/React and mapper tests. Exercise all six inline cases and the Korean display, headings, lists, table cells, escapes, code, mixed prices/skills, streaming, invalid input, cache reuse and stale/offscreen completions. Recheck FeedPerformanceAndSemanticsTest, threadFeedNativePerf and Bot mapper. Native frame budgets are 16.7/8.3 ms at 60/120 Hz. Unit counters cannot prove device frame times.
- Run mobile tests, compiler coverage, release Kotlin and debug tests, recursive typecheck, oxlint, ratchets, nine catalogs, discipline and diff checks. Independent exact-head review before one push and Ready PR. Coordinator owns Release Hermes, Swift interaction runs and paired screenshot evidence on Mac. Unrelated Markdown subset gaps above remain separate work.

### D-1 revision after review of a584ce60cf

The reviewer reproduced a P1 at the enriched parser boundary. With math enabled, MD4C
(enrmrkd.c:3158,3336,3700 in the installed mobile fork) misses `$x$는`, consumes a
partial bracket slash, and accepts bracket pairs across code. Before passing the viewer
**display copy** to EnrichedMarkdownText, protect code spans, fences and destinations,
recognize all four forms with the same guards as the feed, escape rejected delimiters
(including literal bracket backslashes), and use bracket syntax for dollar formulas
adjacent to letters where the fork would miss the closing or opening mark. Preserve the
original source for actions and edits. Pin a test against the installed C parser with
mobile flags that asserts observed text, code and math events including Korean. Keep
multiline displays together in the streaming splitter, with matching closers. Blank
paragraph boundaries in native Markdown delimit blocks. Display promotion applies to
standalone paragraphs. Test normal multiline displays and incomplete prefixes.

On reuse, scope content versions to a block binding within the row. Preserve outstanding
work for an unchanged prefix when only the tail version advances. Require live row ID,
binding generation and current range/key before any delayed paint. A hit must never
rebuild a cell, even when a restored styled entry has new owners.

## Verification

Observed on the mobile branch goat/9c756da6 (2026-12-15). Disk preflight and frozen install passed.
Gate D-1 failed at a584ce60cf (one P1) and passed at 5a05476210 (zero P0/P1).
RED at 3f2925fea1 produced 174/183 Kotlin fixture checks, two failing JUnit cases,
a split bracket display, a missing Bot preference and a missing viewer module.
443098d007 adds the native runs, worker queues, theme setting, viewer guards and tests.
During implementation the focused mobile run passed 83 tests, the Kotlin harness passed
183/183, the Gradle release compile and 26 debug tests passed, and the installed C
parser probe reproduced the corrected text. The Android reuse test explicitly lays
out its attached wrap-content view before comparing heights. The exact-head reruns
and final review are recorded in the PR. The code preserves raw row selection through
apps/mobile/modules/goat-thread-feed/ios/FeedTextSelection.swift:5–27 and Android
spanned text. The pixel cache uses the allocated formula slot as the width constraint.
The Swift harness exercises parsing and slots without the CocoaPods binary.
At 7aae809312 the first final review found two P1s. Reproduced viewer changes to autolinks,
list fences and indented displays with two failing tests. The revised C probe now also checks
the href and code events. The iOS renderer keeps weak references to deferred block bindings
and retries when the same binding returns to the feed viewport. The scroll-away and return
test in apps/mobile/modules/goat-thread-feed/tests/ios/ViewTests.swift requires the Mac harness.
NOT RUN: Apple SDK build, Catalyst tests and real 60/120 Hz frame measurements on Linux.
NOT RUN: Release Hermes iOS Simulator (delegated to thr_9e715430).

## 2026-12-16 · Korean emphasis around inline math (IMG_3409)

Reported (owner, real iPhone screenshot IMG_3409): Korean study notes showed raw `$…$` beside particles
and literal `**` around bold that holds a formula.

Observed on 09774ab723 (goat2) with the installed enriched-markdown fork (C probe built from
`cpp/enrmrkd/enrmrkd.c` and its WASM build in `markdownDocument.test.ts`):

- `$x$` beside Hangul already renders: #6066's nativeMathMarkdown hands MD4C `\(x\)`. The
  screenshot most likely predates that build (inferred: its `$p = …$,` rendered while `$-2.15$를` did not).
- Still broken: `**확률 $p$**로`, `**로그오즈(…$-\infty$)**를`, italic and blockquote variants.
  MD4C needs a U+2060 joiner before a closing `**` between punctuation and Hangul, and
  `blockEdits` in packages/shared/src/markdownCjkEmphasis.ts returned no edits when a dollar sat inside
  emphasis (09774ab723 markdownCjkEmphasis.ts:199).
- The native thread feed (modules/goat-thread-feed/ios/FeedMarkdown.swift) already renders every snippet
  correctly (CJK flanking at FeedMarkdown.swift:319-320, formulas opaque); observed with a Swift driver over
  the shipped file. Web (remark-math + remarkCjkEmphasis) renders them as the fix now does.

Decisions (the change is limited to prose emphasis around a formula with math on):

- nativeMathMarkdown keeps #6066's scan and passes the shared repair
  (`commonMarkCjkEmphasisEdits(markdown, {formulas, textDollars})`) the formulas it hands MD4C and the
  dollars it escaped. The repair trusts a one-line formula only inside one prose text run of the plain
  parse (a price pair across bold, a link or a cell stays cautious) and parses a same-length masked copy
  with remark, without remark-math: a trusted formula is an opaque `%x…x%` atom (pipes and backslashes
  kept, so cell splits keep their escape parity), a block touching an untrusted pair gets no edits, an
  escaped dollar is text, a
  dollar the scan skipped (an indented continuation, a destination, code) keeps the cautious formula
  rules, and blocks holding a multi-line formula stay as authored.
- A copy keeps #6066's display when the parsers can read its structure differently: a tab in a line's
  indentation outside fences, an indented line the scan skips that holds `$`, `\(` or `\[`, or a bracket
  opener in a destination, autolink or code span the scan skips (MD4C resolves bracket math before links,
  images and code), or a dollar or bracket opener behind a fence marker the parsers may not read as one
  (indented four columns or by a tab, or a backtick in a backtick fence's info string). A formula
  with an unescaped pipe is not trusted, and beside a table delimiter row a paragraph with one gets no
  repair.
- Bracket math keeps #6066's one-unit letter rule and adds one case: a dollar formula beside a joiner
  the repair inserted (MD4C would not close it), unless the body holds the bracket closer (enrmrkd.c:3161).
  A wider code-point rule was tried and dropped: the scan can misread code spans and destinations.
- With math off the display copy is the source, as on goat2 (bold around a dollar still leaks there).
- Notes keep #6066's copy byte for byte (formulas only, no repair): their checkbox guard matches native
  taps against labels it rebuilds with remark (features/notes/note-markdown.ts).
- `nativeDisplayMarkdown` reuses a streamed reply's settled prefix with the native stream cache's guards
  (findSafeSettledPrefixEnd, tailStartsWithSafeNonContinuation, a whole pass for reference definitions,
  table delimiter rows or a reply the guards above exclude) and only where the math scan has no code span or fence open.
- The repair parses a reply twice more than goat2 and reads formula bodies remark-math hid, and micromark
  pairs each emphasis run by searching back through its paragraph. A reply whose emphasis runs times
  characters, summed over blank-line chunks, exceed 1,000,000 keeps #6066's copy (about 10 ms at worst).

Review (codex gpt-6.3-astra, high, default tier): rounds on 0e96888003 and 69395a0b42, then fresh final
reviews on 0d1014d206, 02c5de3084, d496309d5b, 2fe0cedfe6, e054c039e2, c2816b4456, 24263e2f80, b3c8adbd49,
878870efc4, 34796b4a31 and 7078cb77f0. Their P1s (notes tap
identity, cache reuse, a code-span lookahead, skipped dollars, remark-math on the masked copy, conversions
in misread code, destinations and math-off fences, price pairs across emphasis/links/cells, an erased pipe
escape, a skipped bracket opener capturing a new closer in an indented line or an image destination, tab
indentation read as code, a table guard that varied by cached piece, emphasis edits inside an untrusted
`$수_{1}+수_{2}$`, an indented opener skipped under a pending `$$`, a `\\|` read as escaped, a table delimiter
regex quadratic in a space run, an indented `~~~` read as a fence, unmatched emphasis inside a display formula
slowing the parse) are pinned in note-markdown.test.ts,
markdownDocument.test.ts and nativeDisplayMarkdown.test.ts; each repro failed on the reviewed head with an
assertion mismatch or a thrown parse. Fail-before for the bug: 11 display tests failed on 09774ab723.

Differential fuzz against goat2 through the installed MD4C WASM (160,000 inline cases, then 150,000 and
180,000 more with 80,000 line-structured documents, destinations, autolinks and code spans holding
bracket openers, underscore formulas between Hangul, pending displays and backslash-escaped pipes: mixed space/tab indents, nested lists and quotes, fences, table
rows, 1-3 blank lines, CRLF, BOM): math off identical bytes; math on without a new joiner identical AST;
repaired cases (15,855, 10,053 and 12,671) keep identical code, links, images, table column counts and formulas
and add no visible text; every streamed prefix and every cache primed with a random prefix equals one
whole pass; notes copy equals the goat2 function. The table delimiter check runs once per line (8k/16k/32k
leading spaces: 4.1/4.7/9.1 ms). Multi-line formula blocks are skipped with one forward cursor (100/200/400 display-plus-prose pairs:
8.5/17.6/37.1 ms in Node). Notes copy: 60,000-case
fuzz equal to the goat2 function.

Follow-ups: bold around a formula still leaks as on goat2 with math off, on an indented list
continuation, beside an untrusted dollar pair or a pipe, and in a reply with a tab-indented line; with math off goat2 already accepts a tap on a code-hidden spoiler task such as `||$HOME$||` that
matches a later task; an escaped table pipe beside a formula can leave emphasis unrepaired; iOS Copy as
Markdown keeps joiners (as for other CJK repairs).

NOT RUN: paired Release Hermes iPhone 17 screenshot of IMG_3409 (agent device access is off for this lane's
thread: device_agent_access_disabled; the coordinator captures it on another Mac).
NOT RUN: goat-pen-rs in the simulator build (no reachable Mac has the iOS Rust targets; owner-only install).

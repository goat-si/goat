# MOB-9: both native apps read Markdown only through the Rust core

## Goal
Delete the Swift and Kotlin parsers for Markdown blocks, inline text, `<details>` and images, with the copies of the link and image checks.
`crates/goat2-client-markdown`, exported by `crates/goat2-client-ffi/src/markdown_ffi.rs`, is the only parser. Without the core a message
is plain text with no link and no image.

## Baseline & Audit Evidence
Base: `d72d3a7f71` on `goat2`.

| Behaviour | Found on the base | Handling |
|---|---|---|
| iOS blocks and inline text | with the core Rust parses. The Swift parsers compile only without it | delete them. Without the core: one paragraph, one text span |
| iOS link and image checks | `fallbackClassifyMarkdownLink`, `fallbackClassifyMarkdownImageSource` and `MarkdownAppLinkFallback.swift` compile only without the core | delete them. Without the core every address is blocked |
| iOS frontmatter and task checkbox | second copies without the core | delete them. Without the core the text stays unchanged |
| Android blocks | `parseLeafBlocks`, `parseLines` and `parseList` in `RichMarkdownBlocks.kt` run when Rust gives no document, also in a shipped build | delete them, one plain paragraph instead |
| Android inline text | `parseInlineToAnnotatedStringOrNull` gives null when the text reads as a block (`1. foo` or `- x` in a table cell). `appendInline` in `RichMarkdownInline.kt` then parses it in shipped builds with the core | new Rust export for inline text alone, then delete `appendInline`, `findClose` and `matchLink` |
| Android `<details>` | `splitMarkdownDetails` runs in shipped builds for the GenUI budget and for messages with `::artifact-template` | export the Rust `split_details`, delete `MarkdownDetailsParser.kt` |
| Android images | two scanners, `parseMarkdownImageMatches` (paragraph media, notes) and `findMarkdownImageSpans` (gallery), run in shipped builds and disagree on escapes, nested brackets and code | one Rust export for both |
| Reference links and footnotes | literal in Rust by design. `MarkdownReferenceLinks.kt` resolves references on the parsed blocks | unchanged |
| iOS images | `ThreadMarkdownImage.imageMatches` and the code span scan of `ThreadMarkdownMixedImages` run in shipped builds | the same Rust export |
| Media without the core | both apps still find images, videos and lone video links in plain text | none of them without the core |
| Android video links | a lone `[x](file:///a.mp4)` or `[x](javascript:alert(1)/a.mp4)` becomes a video card, whose address goes to the host. HTML videos are checked, this link is not | one check for all of them, with the strict verdict of Rust, so `file%3A///a.mp4` is refused too |
| Nesting limits | Rust `MAX_NESTING` and `MAX_DETAILS_NESTING` (16), tables 32 columns, 200 rows, 2000 cells | the Rust limits count |

## Decisions
Made by the lane.

- New exports in `markdown_ffi`: `parse_markdown_inline(text, enable_math)`, `split_markdown_details(text)` and `find_markdown_images(text)`. All give
  UTF-8 and UTF-16 ranges, keep the 4 MiB limit and give an empty or plain answer on a panic.
- `find_markdown_images` gives the strict verdict of `classify_image_source_strict` with every image. The checks of each app on workspace files stay
  behind it.
- Not touched, because #7857 and #8030 own them: `RichMarkdownDocument.kt`, `RichMarkdownDocumentCache.kt`, `MarkdownAppLinks.kt` and the inline mark files.
  What they call keeps its name and signature: `parseRichBlocks`, `findInlineImages`, `isClosingFence`, `MARKDOWN_FENCE_OPEN`, `DISPLAY_MATH_START`,
  `isEscapedClosingDollars` and `findClosingBackticks`.
- Stays native: line checks that decide where a streamed text can be cut, fence checks of the GenUI and LiveHTML splitters, file link checks,
  SVG sizes, the mapping of Rust records to views, and `RustRichMarkdownBridge+RawBlocks.swift`, which cuts source by the ranges Rust gives.

## Work
1. Rust: the three exports with inline tests.
2. iOS: delete the code above, keep the caches and the line checks of the streaming tail.
3. Android: move the callers to the exports, then delete the parsers.
4. Tests: a test of a deleted copy goes once Rust covers its rule. Tests of what a reader sees move to the lists that run with the core.
5. Checks of iOS on a Mac and of Android on Linux, review, screenshots, pull request.

## Review
- Plan audit by gemini-4-hydrogen at high effort of `f638f3d137`: NO-GO. Taken: the Android video links, media without the core and the iOS image
  scanner, the last three rows of the table above. Also taken: the strict verdict refuses workspace paths, so it is no filter for images.
- Not taken: the Swift types `InlineMarkdownParser` and `MarkdownBlockParser` stay as entry points with their caches, so their callers compile.
  An image inside a link and a `<summary>` that belongs to an inner fold are read as the deleted Kotlin code read them. A resolved
  reference link passes the check of Rust before it opens.
- Left open: the notes editor styles inline text with its own patterns (`NoteLiveEditor.kt`, `renderInlineMarkdown`). It checks an address on tap.
- Running the old iOS tests with the core for the first time showed two faults that ship on the base, both fixed. A streaming quote lost its first
  lines after a line with only `>`, and a bare `goat-thread://` link showed its address where the id belongs. Three tests had expected what only
  the Swift copy did: an open `file://` link, a list nested by two spaces, and a cache that the core does not fill.
- Code review by gemini-4-hydrogen at high effort of `74f325d225`: GO-WITH-FIXES. Fixed: a lone `[x](file:///a.mp4)` was a video card on iOS too (P1).
  On Android a paragraph without an image crossed to Rust on every frame, a refused video address went on to the image loader, and hidden characters
  passed in `data:video/` and bare addresses (P2).
- Not taken (P3): marks are still drawn in plain text without the core, as on iOS before. A text that reads as a block takes two calls, and the body of
  a fold one more.
- Running the old Android tests with the library showed the same kind of difference on head and base. A link to an artifact without words vanished on
  both apps. Rust now gives it its address as label, which the apps replace with the word for an artifact. The other tests had expected what only the
  Kotlin copy did and now expect the Rust result: lazy continuation lines, code indented by four spaces, a blank line inside `$$`, joined bold spans.
- Known gap that ships on the base: for a fence line that contains a lone CR, the GenUI budget counts a card that the parsed blocks do not have.
- Second review round on `74f325d225..b43e1d449f`: GO, no findings.

## Verification
The counts of the final commit are in the pull request.

- iOS without the core as in `native-ios.yml`, with the core only `rust-list-tests.txt`, and the whole package with the core compared with the base:
  the same 15 XCTest tests and one Swift Testing test fail on both.
- Android without the library, and with it only `rustListTestPatterns`, compared with the base.
- NOT RUN: `Build26NewTaskListInboxTests.testALinkIn...` (3 tests). They hang on the Mac that ran the tests, on the base too.
- NOT RUN: a paired simulator or emulator.

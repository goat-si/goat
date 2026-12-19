# iOS feed regex sweep (S7, iOS parity pass 19 P19G-01, P19G-02)

Base: `goat2_native_ios_trunk` 4b2cd35b2e7 (merged in). Branch `goat2_nt_ios_s7_regex_sweep`.

## Why

Parity pass 19 found two reply-text hangs in the native feed's Markdown (P19G-01, P19G-02), and the Android rich-content
lane found 14 to 18 super-linear patterns in code ported from the same RN source. This sweep checks every regular
expression and hand scan on the iOS feed path for two failure kinds:

1. **Time**: each pattern timed on `prefix + unit x N + breaker` for 34 single characters and 29 pairs as the
   unit, 35 prefixes and 4 breakers (`x`, `\r`, `!`, `\n`), at N = 1,000 and 4,000. A ratio above 8 with
   the larger run over 10 ms counts as super-linear. A probe only, never a test (it uses a clock).
2. **Stack and limits**: each pattern that passed (1) runs on 200,000-character lines of each unit after each prefix, on a
   thread with a 1 MiB stack. ICU's `.internalError` flag counts as a finding: ICU's backtracking stack hit its
   cap, and `NSRegularExpression` then reports no match. That is a wrong result, not a crash. No pattern crashed
   the thread.

The hand scans were then timed end to end through their public entry points (below).

## Findings and fixes

| # | Pattern (trunk path:line) | Worst case found | Result | Fix |
|---|---|---|---|---|
| 1 | `ThreadDetailState.swift:588-589, 819-832` parseMarkdownLink at every `[` (P19G-01) | a line of `[` | quadratic, no size cap, in the view body | one forward pass that remembers where no `]` or `(` closes |
| 2 | `ThreadMarkdownImageView.swift:12` `!\[([^\]\n]*)\]\(([^)\s]+)\)` (P19G-02) | `![` x N | 4.9 ms at 1,000, 71 ms at 4,000 | linear scanner, old regex matches |
| 3 | `LiveHtmlSecurityPolicy.swift:160` `(?is)\s+on[a-z]+\s*=\s*(...)` | spaces x N + `x` | 78 ms at 1,000, 1.27 s at 4,000 | `LiveHtmlTagStripper.removeEventAttributes` |
| 4 | `LiveHtmlSecurityPolicy.swift:143-159` lazy element strips `<name\b[^>]*>.*?</name>` and the tag strips | an opener with no closing tag or no '>' repeated (`<iframe>`, `<script>`, `<base`, `<meta `, `<iframe` x N) | 48, 47, 27, 75, 54 ms at 1,000; 0.73, 0.78, 0.41, 1.20, 0.86 s at 4,000 | `LiveHtmlTagStripper` scans (one pass each, same order) |
| 5 | `ThreadArtifactTemplate.swift:130` attribute pairs | `a` x N + `x` | 21 ms at 1,000, 320 ms at 4,000 | scanner |
| 6 | `ThreadTurnArtifactProjection.swift:98` `\s+(?:complete|completed)\s*$` | spaces x N + `x` | 71 ms at 1,000, 1.26 s at 4,000 | `(?<!\s)\s++(?:complete|completed)\s*+$`: same matches, one try per run of spaces |
| 7 | `ThreadPendingRequestsView.swift:259` computer-use permission text | `screen` + spaces x N + `x` | 18 ms at 1,000, 362 ms at 4,000 | the two `\s*` around `(?:&|and)?` made possessive |
| 8 | `ThreadRichFenceRoute.swift:31` fence title | `title="` + 200,000 `a` | ICU limit: no title | `RichLineScanners.fenceTitle` |
| 9 | `RichBlockDetector.swift:112` fence title | the same | ICU limit: no title | the same scanner |
| 10 | `MermaidDiagramView.swift:593` sequence message line | `a -> b : ` + 200,000 spaces + `x` | ICU limit: message dropped | `RichLineScanners.sequenceMessage` |

Possessive forms did not help 8 to 10: ICU keeps per-iteration state inside an atomic group too, and the possessive
variants hit the limit on more inputs than the originals (probe: 15 to 29 inputs against 11 to 14).

### Character classes the scanners must copy

The differential tests found two ICU details that a scanner has to copy exactly:

- ICU's `\s` is the Unicode White_Space property (`Unicode.Scalar.Properties.isWhitespace`): it includes U+0085 and
  U+000B, and excludes U+001C and U+180E. The first versions of the image, sanitizer and template scanners used
  `[\t\n\f\r\p{Z}]` and missed U+0085.
- ICU's default `\b` is never true before a Grapheme_Extend or format (Cf) character, and otherwise compares with the last
  earlier character that is neither (rematch.cpp `isWordBoundary`). `<meta\u{180E}http-equiv>` and
  `<foreignObject\u{200B}/>` are not tags to ICU.
- `LiveHtmlTagStripper` compares against lowercase literals, so names with capitals (`foreignObject`) are lowercased first.

## Linear and within ICU's limits (checked, unchanged)

`ThreadFeedLink.swift:38, 39, 43 (2), 47, 48, 57, 59, 65 (2), 69 (2)`; `ThreadArtifactTemplate.swift:33, 34, 126`;
`ThreadTurnArtifactProjection.swift:17, 79, 100, 102, 105, 108, 112, 119`; `ThreadPromptLink.swift:22, 46, 47, 54, 55`;
`ThreadMediaModel.swift:415, 429 (2)`; `ThreadFloatingControl.swift:110`; `FloatingWorkingStatus.swift:154`;
`ThreadMessageAttachmentsView.swift:158`; `ThreadMcpAppHost+Requests.swift:49`; `ThreadMcpAppGates.swift:33`;
`ThreadFeedLinkMenu.swift:73`; `ThreadPendingRequestsView.swift:258, 260`; `LiveHtmlSecurityPolicy.swift:169` (SVG href, still a regex), `:328`;
`MermaidDiagramView.swift:559-563, 650, 687, 738`; `RichBlockDetector.swift:106, 1256`; `TurnArtifactModels.swift:186, 187, 366`;
`GoatFileEntryGlyph.swift:164`; `ThreadDetailViewModel+SideChat.swift:13` (a Swift `Regex` on composer text, checked as
the equivalent ICU pattern).

## Hand scans, end to end

Timed through their entry points on 2,000 and 8,000 repeats of 88 units (including `- \n`, `|a|\n`, "```\n", `<details>\n`, `[a](`, `**`, `<!--`)
after 14 prefixes, with `x` or `\n` last: `InlineMarkdownParser.parse`, `MarkdownBlockParser.parse` (both soft-break
modes), `splitStablePrefixAndTail`, `RichBlockDetector.extractSegments` (plain and inside a fence), `parseFenceMetadata`,
`MermaidParser.parse` (flowchart, sequence, state, class, ER, xychart, header), `GoatChartParser.parse` and
`tryRepairPartialJSON`, `ThreadFeedLink.classify`, `ThreadMarkdownImage.imageMatches`, `ThreadArtifactTemplate.segments` and
`directive`, `ThreadRichFenceRoute.endsInsideOpenFence` and `fenceTitle`, `LiveHtmlSecurityPolicy.sanitizeFragment`.
Two came out flagged and were timer noise on short runs: the Mermaid flowchart over many lines (0.16 s, 0.32 s, 1.40 s at
10,000, 40,000, 160,000 lines) and the sanitizer on `<a` x N (0.17 s at 32,000 characters, 0.45 s at 128,000; each
stage measured linear on its own).

## Tests (red first)

- `ThreadFeedMarkdownScanTests`: link and image scans against the old scans, and a read counter bounded on 200,000-character
  lines. Red: the scan entry points did not exist (compile). The whitespace edge cases failed 2 assertions on the first
  image scanner (U+0085, U+000B) before `5c94de38b81`.
- `ThreadFeedRegexSweepTests`: sanitizer, template attributes, completion suffix and permission pattern against the old
  patterns on 4,000 seeded random inputs each plus listed edge cases, and bounded counters on 200,000-character input.
  Red: compile (the scans did not exist). While building them, this comparison caught the U+0085, format-character
  and `foreignObject` mismatches above.
- `RichLineScannersTests`: both title patterns and the sequence pattern against the old regexes (8,000 sequence lines, 1,324 of
  them reaching a full match), bounded counters, and the public entry points on a 1 MiB-stack thread with
  200,000-character lines. Red: compile; the old regexes return no match there (probe: `.internalError`).
- Regexes kept as regexes (6, 7) have no counter. Their tests compare with the old pattern and run the worst case at
  200,000 characters, where the old pattern needs minutes to hours. A regression shows as a hung test.

## Out of scope

- `ConversationFindModels.swift:113-114` (P19G-03): the same quadratic shape as RN `conversationFindMatches.ts:41-42`,
  only while Find is open; waits for the RN fix, as ruled.
- The GenUI module (#6770, landed) has no regular expressions; its fence scan is linear (P18G-01).


## Evidence

Headless renders (`THREAD_FEED_EVIDENCE_DIR`, 9 render suites, 29 tests): 44 PNGs, Light and Dark of 22 feed surfaces
(rich fences and artifact chip, live-html error banner, live visual expand, Mermaid viewer, artifact template card, link
long-press menu, web and workspace media links, image retry, pending approval and question cards, folded turn, empty
thread, and others), rendered from this head and from the trunk versions of the nine changed sources: all 44 are
byte-identical (`cmp`).

## Checks on this head

- `swift build --build-tests -Xswiftc -warnings-as-errors`: exit 0
- `swift test -j 4`: 2,542 XCTest, 76 skipped, 0 failures; Swift Testing 712 passed
- `xcodebuild build -scheme GoatMobileiOSCore -destination 'generic/platform=iOS Simulator' SWIFT_TREAT_WARNINGS_AS_ERRORS=YES`: BUILD SUCCEEDED
- `node scripts/check-discipline.ts origin/goat2_native_ios_trunk HEAD`: 0 findings

NOT RUN: simulator or device (the change has no visible effect; renders above), live host.


## Review and follow-up

Independent review (Codex gpt-6.1-terra xhigh, read-only, on 139390c667a): PASS, no P0 or P1. It compared old and new
output for all 1,112,064 Unicode scalars at each boundary (after a tag name, before `on`, inside an event value, after
`title=`, after `:` in a Mermaid line) and on 80,000 random sanitizer inputs with no difference. One P2: the template
attribute scanner's `\w` (Swift Unicode properties) disagreed with the system ICU on 39 scalars from U+F870, so
`::artifact-template{x\u{F870}artifact_kind=document ...}` parsed on this head and not on the trunk. Fixed by asking ICU
itself for each distinct scalar, cached (`IcuWordClass`), with a test over every scalar in the key position (red: U+F870
onward).

## Items the pass-19 audit did not classify

- `AttributedString(markdown:)` is not on the thread feed path. It renders reply text in the GOAT Bot chat
  (`GoatBotChatFeedViews.swift:226`, the S2 lane), the agent awareness rows and the pull request review screens.
- The Mermaid line patterns (`MermaidDiagramView.swift:559-563, 593, 650, 687, 738`) are in the sweep: 593 was
  stack-limited and is a scan now (row 10); the rest are linear and within ICU's limits; the parser was timed end to end.
- The `<details>` fold: the native feed draws no folds (the tags stay text), so there is no fold scan to check.
- P19G-04 (lazy `.*?</...>` strips in `LiveHtmlSecurityPolicy.swift:142-151`) is row 4.


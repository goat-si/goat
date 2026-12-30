# MOB-8: both native apps read app links, push payloads and inline marks with the Rust core

## Goal
Delete the Swift and Kotlin parsers of app links and push payloads (`GoatDeepLink`) and of `:mark[...]` (`InlineMarkScanner`,
`InlineMarkBlocks`, `InlineMarkAttributes`). Rust checks and reads, the apps only turn the answer into their own screens and styles.
Without the core no link opens, no push routes, and a mark reads as the text it was written as.

## Baseline & Audit Evidence
Base: `0fdd68d4a5` on `goat2` (contains #7941, #7983, #7992, #8001, #8008 and #8019).

Two assumptions of the brief did not hold, so the missing parts move to Rust before the copies are deleted.

- `parse_deep_link_url` knows seven targets. The apps have about sixty pages. In shipped iOS builds most links pass the Rust check, get the
  answer "no such route" and are then read by Swift. `https` links never reach Rust on either app.
- `inline_marks_ffi` reads the source of a message. Both feeds read marks after the Markdown parser, on text whose code, formulas and links
  are blanked, and need the source ranges, the kept backslashes, cut excerpts and the marks that are open at an image.

| Rule | iOS | Android | Rust today | Handling |
|---|---|---|---|---|
| Web hosts | 5, without `trygoat.ai` | 4, without `nightly.app` and `www` | all 6 | the Rust list |
| `http`, user info, other ports, foreign hosts | refused | refused | refused | Rust |
| Control characters, raw, encoded or encoded twice, C1, U+2028 | refused, partly by Swift | `https` only | raw and ASCII encoded | Rust refuses all of them on both schemes |
| Backslash, `.`, `..`, also encoded once or twice | refused | `https` and pushes only | refused | Rust, on both schemes |
| Encoded slash | only in the repository of a pull request and in a note, through `urlForCoreCheck` | only in the repository | refused everywhere | Rust gets this one exception. Each part is checked by itself |
| Empty segments | refused on `https`, incomplete threads and bots open their tab | the same for threads | dropped | Rust gives the tab |
| `approve`, `mesh-join`, `web-login`, `expo-*`, `connect-onboarding`, sign-in callbacks, `settings/auth`, `settings/waitlist` | refused as written | refused | the first three | Rust refuses all, after decoding and behind `/--/` |
| `share-handoff` | app scheme only | no page | unknown | Rust refuses it on `https` |
| `threads/<id>?machine=` | read | opens the Threads tab | `machine` is dropped | Rust gives machine and thread, so Android opens these links too |
| `thread/...`, `bot/<machine>/<bot>/<task>`, `approvals/<machine>/<id>` | read through Rust | nothing opens | read | Rust gives the page the apps know |
| Prompt of a thread link | Swift cuts and cleans it | Kotlin | `links/prompt.rs` | Rust |
| A pairing link with a relay that is not `wss` or `https` | refused | opens | refused | Rust |
| `+` in a query | stays | a space | a space | a space, as the web writes it |
| Length | 4,096 bytes, but a longer link was read by Swift | 2,048 on `https` | 4,096, more with a prompt | Rust. `new?prompt=` gets the length of a thread prompt |
| Push: other names of a kind, `prRepository`, a pull request known by its number, bots before requests, negative badges, dismiss in `type` or `kind` | Swift rewrites the payload before Rust reads it | missing, except in the copy without the core | missing | moves to Rust |
| Push: project, version, machine label, actions, web address | Swift reads them | Kotlin reads them | missing | new `details` of the Rust answer |
| Push with a link to any page (`/library`, a pull request with `owner%2Fname`) | opens | shipped builds drop the push, only the copy without the core opens it | refused | new `page` route in Rust |
| Repository with groups | read | read | exactly `owner/name` | Rust takes groups |

| Marks | Swift and Kotlin | Rust today | Handling |
|---|---|---|---|
| Grammar, blocks, code, tables, attributes, nesting | the same, checked by the host vectors | the source of truth | Rust |
| Ranges | bytes on iOS, UTF-16 on Android | UTF-16 of the shown text | source ranges in both units |
| Parsed text: blank paragraphs end a mark, a blank (U+0000) ends attributes, backticks and backslashes are text | yes | no | new way to read in the same scanner |
| Kept backslashes (U+0001) | yes | no | Rust |
| Excerpt with a lost opener or a cut end | yes | no | Rust |
| Live text: cut attributes show with the rank and tone read so far | yes | gives a prefix length | Rust |
| Marks open at an image, at most 8 | yes | no | Rust gives what closes and opens them |

## Decisions
Made by the lane.

- New `links/app_link.rs` with the export `read_app_link(raw_url)`. It gives the decoded path parts, the query, the prompt, the address without
  its scheme and whether a computer was named. `parse_deep_link_url`, its targets and the cold start buffer keep their shape. The new function runs
  the same checks and also refuses what `parse_deep_link_url` refuses for a security reason.
- The table from path to screen (`GoatLinkMatcher`, `GoatRouteName`) stays native. Its values are types of each app. It no longer decodes anything.
- The scheme a build registers stays a native check, because only the build knows it. Rust accepts the GOAT schemes and `https`.
- Scanner modes live beside `parse.rs` in `goat2-contracts`, so host, web fixtures and feeds keep one scanner.
- The look of a mark (`GoatMarkTheme`) stays native. It is not part of the scanner, and it picks a line or ink that is readable on the surfaces
  of the app, which `resolve_mark_palette` does not know. The host palette vectors keep checking it.
- A cheap native check stays in front of the calls. It skips text without `k[` or U+0001, except a cut excerpt (`]`, or `:m` before
  "…") and live text that ends in the start of `:mark[`.
- `pair.goat.si` and `goat2.app` stay with the pairing parser. They are no address of a page.
- Android reads sign-in callbacks before it reads a link as a page, as before.
- A page name written with percent escapes (`https://goat.si/%70air`) is refused, so it cannot pass a check on the written address.
- Without the core: `nil` or `null` for links and pushes, unchanged text for marks.

## Work
1. Rust: `app_link.rs`, push normalizer, scanner modes, FFI, inline tests.
2. iOS: `GoatDeepLink.swift`, `GoatLinkMatcher.swift`, delete the three mark files' parsers.
3. Android: `GoatDeepLink.kt`, `GoatLinkMatcher.kt`, `RustDeepLinkRouterBridge.kt`, the mark files, bridges in `uniffiDirect` and `uniffiStub`.
4. Tests that open a link, route a push or read a mark move to the lists of tests that run with the core.
5. Checks on mac-studio (iOS) and lidge (Android), review, screenshots, pull request.

## Review
Plan audit by gemini-4-hydrogen at high effort. Round 1 was NO-GO: folders of Windows computers in a query, sign-in callbacks on Android,
two checks of message links that opened without the core, and excerpts that the native check skipped. Round 2 was GO-WITH-FIXES: pairing
relays, `/--/share-handoff`, foreign schemes and unsafe web addresses in a push, and lost machine names. All were fixed.

Code review by the same model at `c8a70677fe`, round 1: NO-GO. Fixed:

- An address of GOAT's own sites that Rust refuses (`https://goat.si//pair`, `/x/../pair`, `pair.goat.si/?pen=`) went from a message to the browser,
  on Android and in part on iOS, as before this change. It opens nowhere now. The home page and pages only the site has still open.
- A push could open a prepared Git action, a new computer or the deletion of the account. Rust refuses these pages in a push.
- `files//etc/passwd` gave an absolute path. Rust refuses every empty segment that is left.

Not changed: a push that names the scheme of another build of the app opens its page on iOS, as before. It already reached this app. A pairing
link with a bad code opens the pairing page, whose parser refuses the code. Thread ids with a slash do not exist on the host.

## Verification
iOS and Rust at `c8a70677fe`, on mac-studio.

- `cargo test` for `goat2-client-ffi`, `goat2-client-core` (links, notifications) and `goat2-contracts` (inline marks), and Clippy with
  `-D warnings`: pass.
- iOS without the core, clean build, without `rust-list-tests.txt`: 4,000 tests, 13 skipped, 0 failed.
- iOS with the core, only `rust-list-tests.txt`: 698 passed, 0 failed, and then the merged push test, which passed by itself.
- 60,000 generated texts through the old Swift scanner and the Rust scanner: they differ only in live text and escaped braces. The comparison
  is not committed.
- The static text of a whole message (macOS, `ImageRenderer`) draws no marks, before and after this change. The images use the paragraph view.
- NOT RUN: `Build26NewTaskListInboxTests.testALinkIn...` (3 tests). They hang on this Mac, on the base too.
- NOT RUN: a paired simulator or emulator.

## Android tests
Without the library no link opens, no push routes and no mark is read, so every test that does one of these is in `rustListTestPatterns` and
runs in `testPreviewDebugRustListUnitTest`. This includes the refused web links of `Beta20AppLinksBgSyncWidgetFoldTest`. They pass without the
library too, but only because nothing opens there.

Cases that repeated the Rust tests are gone. The app keeps one case for each route it maps to a page, and every address that has to be refused.

| Removed cases | Rust test |
|---|---|
| `AndroidTF5AShellPushResilienceTest`: links of a bot, thread and dismiss push | `push_normalizer_handles_threadless_bot_reply_needs_you_and_structured_entities`, `every_name_of_a_kind_opens_its_page` |
| `Beta18PushAuthCreditsTest`: other names of an id, a pull request known by `number`, an artifact by `nodeId` | the same two and `a_push_carries_the_details_of_its_page` |
| `Beta19FfiWire5CloudAuthPushPairingTest`: thread, bot, decision, handoff and pull request from a stand-in for Rust | the same, and the table in `Beta18PushAuthCreditsTest` with the real library |
| `Beta20AppLinksBgSyncWidgetFoldTest`: a second host, encoded values in a query | `a_link_gives_the_path_the_apps_match`, `a_link_keeps_its_query_its_address_and_its_prompt` |
| `InlineMarkTest`: four excerpts | `excerpts_live_text_and_kept_backslashes_read_clean` |

Changed samples: a pull request push names `owner/name`, a thread id holds no slash, and the links in two tests of the Kotlin Markdown parser use
`example.com`. Each `BotThreadRoutingLiveTest` opens a cloud vault of its own, because the library keeps one for the whole process.

Runs at `395ead4c9d` on Linux, preview debug, base `ded2ed1400`:

| Task | Library | Run | Skipped | Failed |
|---|---|---|---|---|
| `testPreviewDebugUnitTest` | no | 4689 | 22 | 0 |
| `testPreviewDebugComposeUnitTest` | no | 564 | 0 | 0 |
| `testPreviewDebugRustListUnitTest` | yes | 587 | 0 | 0 |

`compilePreviewDebugKotlin` passes with the flags of "Native Android fast compile".

NOT RUN: the dev, dev cutover and production flavors, an emulator or a phone.

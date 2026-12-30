# MOB-4: both native apps read internal deliveries and assistant replies through the Rust core

## Goal
Delete the hand-written Swift and Kotlin copies of the internal-delivery, remote-report, gate-script and assistant-reply rules, and use
`crates/goat2-client-core/src/internal_delivery` through `internal_delivery_ffi.rs` for every caller.

## Baseline & Audit Evidence
- Base: `106ddf112a8` on `goat2` (contains #7941 and #7983).
- Observed in the code: on Android the Kotlin rules were more than a stand-in. They also ran in production, over every answer of Rust and
  wherever Rust answered nothing, because the app did not tell Rust who created the message.
- Observed in the code: `ThreadAssistantReplyFallback.swift` also held `ThreadLeafDirectives`, which `GoatBotPageProjection+Helpers.swift`
  used. That file therefore had a third caller, and a fallback of its own that rests on the deleted one.

| App function | Rust function | Difference found | Handling |
|---|---|---|---|
| `ThreadRemoteReportsParser.parse` | `parse_remote_reports` | none | bridge |
| `sanitizeLeakedProtocolTags` | `sanitize_assistant_reply` | Android called `sanitize_assistant_text`, which leaves `<remote_reports>`, and cut the rest in Kotlin | Android calls the reply rule, as iOS does |
| `visibleAssistantReply` | `sanitize_assistant_reply` | none | bridge |
| `classify` | `classify_internal_delivery` | Android sent no creator, so Rust did not see decisions, PR updates and board wakes of the system | Android sends `createdBy = "system"` for a system item |
| `classify` of an unrecognised system text | `SystemNotice` | the app draws those from the item, not from the text | a notice without a bot route stays "no delivery" |
| `stripEnvelope` (Android) | `strip_internal_envelope` | Rust keeps leaked `<remote_reports>` tags, and the `[0-token gate woke]` and `[Triggered by schedule task: ...]` lines | the reply rule runs over the body, and `ThreadGateScriptMatcher` reads those lines |
| `hasHostEnvelopePrefix` | `classify_internal_delivery`, `parse_pr_watch_wake`, `parse_board_wake` | `<goat_skill` alone is no envelope here | excluded, as on iOS |
| `isHiddenInBotChat` (Android) | `is_hidden_in_bot_chat` | no production caller | deleted |
| `evaluateBotChatCleanView` | `evaluate_bot_chat_clean_view` | a second cleaning pass over the answer of Rust | deleted, Rust already runs the reply rule |
| `isSuppressedAssistantMessage`, `Beta18NoReplySuppression` | `is_suppressed_assistant_message` | none | bridge, same signatures |
| `isWholePlaceholder` (iOS) | `is_no_reply_suppressed` | none | bridge |
| `stripLeadingRuntimeNotes` (iOS) | private in Rust | not exported | exported as `strip_leading_runtime_notes` |
| `isBoardWakeText`, `ThreadBoardWakeParser.parse` (iOS) | `parse_board_wake` | none | bridge |
| `parseGateScriptOutput`, `stripEnvelope`, `boardID(from:)` (iOS) | same names | no production caller | deleted |

## Decisions
Made by the lane.

- Without the library every bridge answers "nothing to hide, nothing to classify" and returns the text unchanged. It never throws.
- The PR update, board card and child wake parsers of both apps stay. They run with the Rust core too, and they make the words of the
  cards. They are no fallback.
- Tests that need a rule are named in `apps/mobile-ios/Tests/rust-list-tests.txt` and `rustListTestPatterns`, so CI runs them with the library.
- A line that holds only leaked blocks is stripped also when a second block opens on it (`<USER_REQUEST>a</USER_REQUEST> <ADDITIONAL_METADATA>`).
  Rust left both visible and the Kotlin rule did not. A sentence that names two tags stays.
- A closing tag at the end of a sentence stays, as the Rust tests ask. The Kotlin rule cut it. The host writes that tag on its own line.
- The fallback of `GoatBotPageProjection+Helpers.swift` is deleted as well, because it rested on the deleted file.
- Two Android assertions contradicted what the library already did in shipped builds, and are gone: a `kotlin` fence around `NO_REPLY`
  counts as an answer, and a lone closing tag shows in a streaming bot reply.

## Review
- Plan audit by gemini-4-hydrogen at high effort, two rounds: FAIL, FAIL. The first round's blocking points were withdrawn or planned work.
  The second found the leaked tags in `stripEnvelope`, which is fixed, and the closing tag at the end of a sentence, which is decided above.
- Review of `ad530f021f` by the same model at high effort: PASS, no P0 or P1.

## Verification
The iOS runs are on `27b85c6ac3`, which contains `goat2` `d37359dcb8`. The other runs are on `4bf8da01e42` or later, and no Rust file changed after it.
The Android counts are in the pull request.

- iOS without the core, whole package without `rust-list-tests.txt`: 4,184 passed, 13 skipped, 0 failed.
  Three tests that also failed on `106ddf112a8` pass since #7948, which names them in `rust-list-tests.txt`.
- iOS with the core, only `rust-list-tests.txt`: 531 passed, 0 failed. On `d96e0df8d8` the whole package with the core had the 58 failures of
  the base and one more test, which also fails on the base without the core and passes on this head.
- `swift build --build-tests -Xswiftc -warnings-as-errors` with and without the core, and the iOS Simulator build of `native-ios.yml`: pass.
- `cargo test -p goat2-client-core -p goat2-client-ffi`: 1,772 passed, 0 failed.
- NOT RUN: the three `Build26NewTaskListInboxTests.testALinkIn...` tests. They click in a real window and hang on this Mac, on the base too.
- NOT RUN: a paired simulator or emulator. The screenshots are headless renders of the real feed from host lines.

## Open
- The iOS coding thread draws a settled reply that is only `NO_REPLY`. The base does the same. Android hides it.
- `GoatBotCleanView.kt` and the child wake, PR update and board card parsers of both apps still read host text with rules of their own.

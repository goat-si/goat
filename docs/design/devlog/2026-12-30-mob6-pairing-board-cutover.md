# MOB-6: both native apps parse pairing links and project the thread board only in the Rust core

## Goal
Delete the hand-written Swift and Kotlin pairing link parsers and the fallback projections of the thread board. Use
`parse_pairing_link_json` (`crates/goat2-client-ffi/src/pen_pairing_ffi/link_parser.rs`), `wire_project_board_read_result_json`,
`wire_project_board_update_json` (`mobile_wire_ffi.rs`) and `BoardProjectorHandle` (`board_ffi.rs`) for every pairing input and board.

## Baseline & Audit Evidence
Base: `dcabb37439e` on `goat2` (contains #7941, #7983, #7992 and #8001).

| App behaviour | Difference found | Handling |
|---|---|---|
| iOS pairing service, route check, link pairing, QR validator | shipped builds call the Swift parser. The Rust wrapper `LiveGoatCoreClientPairing.parsePairingLink` has no production caller | `PairingLinkParser.parse` becomes the only wrapper of Rust and the other one is deleted |
| Pasted link with a line break at its end | Swift trims first, Rust refuses it as a control character, and a Rust test fixes that | both wrappers trim white space at the ends. Rust checks everything that is left |
| `t3code` schemes | iOS refuses them, Rust and Android accept them | the Rust default counts. Deep link routing keeps its own scheme list |
| `https` link of a GOAT host with `pen` | Swift returns a plain address, Rust decodes the invite | the Rust answer counts |
| Any host with the path `pair`, non-ASCII manual codes | Swift accepts, Rust refuses | the Rust answer counts |
| `token` in both query and fragment | Swift prefers the query, Rust the fragment | the Rust answer counts |
| Raw invite bytes (`decodePenQrBytes`) | used by the QR validator | the `pen` text goes to Rust with `allowRawQrBase64`. Any answer except an invite is refused |
| Android stand-in parser | runs in builds without the library | deleted with its seam. Without the library every link is refused |
| Board event `provenance` | the Rust wire projector drops it, so both apps read the raw JSON again and took an event without one for trusted | `untrustedSource` on `ProjectedBoardEvent`. Only the kind `trusted` counts as trusted, so a missing or unknown one is marked as external |
| Board summary owner, member count, read-only, tombstoned | dropped by Rust | added to the `Summary` update |
| Board channel `createdAt` | dropped by Rust, and Android sorts by it | added to `ProjectedBoardChannel` |
| `leftAt`, `threadTitle`, `isResolved` on raw events, summary `title`, outcome `status` and `latestSeq`, snake_case input | read by the apps, absent from `goat2-contracts` board types | no longer read |
| iOS `LiveThreadBoardService` second projection | runs when `BoardProjectorHandle` refuses a snapshot, for example a closed enum value from a newer host | goes through the tolerant Rust wire projector. It now also takes read-only and tombstoned from the summary and forgets the old projector scope |
| Archived board channels | Android hides them, iOS listed them | hidden on both |
| Board without `epoch` | Swift accepts, Rust refuses. The contract requires it | refused |
| Live `blocked` event without `urgent` | iOS shows it as urgent after a reload and not when it arrives live | urgent in both |

## Decisions
Made by the lane.

- Single items of a board answer (post result, plan, members, channels, summary) go through `wire_project_board_update_json` in an
  update envelope. That needs no new export, and the apps map only canonical field names.
- Without the core, pairing links are refused and boards are not projected. Nothing throws past the callers that already handle it.
- `normalizeRelayOrigin` stays for relay validation. The base64url copies in both parsers are deleted. `QrApprovalCrypto` and
  `b64UrlEncode` already do the same.
- The scan rules of `QRPairingPayloadValidator` (trusted hosts, repeated parameters, localized reasons) stay in the app.
- `LiveThreadBoardService.readPlan` still reads the plan of the editor itself. Saving replaces the whole plan, so it stops at an outcome
  it cannot read. The Rust projection leaves such an outcome out.
- A post whose answer cannot be read shows the draft. The host has taken it, and an error would make people send it twice.
- `RustThreadBoardProjectorBridge` keeps only what the app calls: reset, mark read and remove. Incremental patches had only a test as
  consumer. The Kotlin wrapper of `BoardProjectorHandle` is deleted for the same reason.
- Tests that need the core are named in `apps/mobile-ios/Tests/rust-list-tests.txt` and `rustListTestPatterns`.

## Review
- Plan audit by gemini-4-hydrogen at high effort: GO-WITH-FIXES. Taken: channel `createdAt`, the provenance rule, no projector scope
  after the tolerant path, trimming on Android, and the test lists.
- Review of `2ef90b4cbd` by the same model at high effort: NO-GO with three blocking points. Taken: an event without provenance counts as
  external, read-only state and scope of the tolerant path, archived channels, a QR test missing in the iOS list. Not taken as proposed:
  an error when the answer to a post cannot be read, for the reason above, and a size check before trimming, because Rust checks the size
  and the characters of the trimmed text.

## Verification
The counts of the final commit are in the pull request.

- iOS without the core as in `native-ios.yml`, with the core only `rust-list-tests.txt`, and the whole package with the core compared with
  the base, which fails 22 tests there.
- Android on lidge without the library, and with it only `rustListTestPatterns`, compared with the base.
- `cargo test` and Clippy of `goat2-client-core` and `goat2-client-ffi`, `check-discipline`, `check:ratchets`, `check-layers`.
- NOT RUN: the three `Build26NewTaskListInboxTests.testALinkIn...` tests. They click in a real window and hang on this Mac, on the base too.
- NOT RUN: a paired simulator or emulator. The screenshots are headless renders of the real pairing and board views, with data that went
  through Rust.

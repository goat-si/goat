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
| Pasted link with a line break at its end | Swift trims first, Rust refuses it as a control character, and a Rust test fixes that | the iOS wrapper trims the ends, as `LivePairingHost.kt` does. Inner control characters stay refused |
| `t3code` schemes | iOS refuses them, Rust and Android accept them | the Rust default counts. Deep link routing keeps its own scheme list |
| `https` link of a GOAT host with `pen` | Swift returns a plain address, Rust decodes the invite | the Rust answer counts |
| Any host with the path `pair`, non-ASCII manual codes | Swift accepts, Rust refuses | the Rust answer counts |
| `token` in both query and fragment | Swift prefers the query, Rust the fragment | the Rust answer counts |
| Raw invite bytes (`decodePenQrBytes`) | used by the QR validator | the `pen` text goes to Rust with `allowRawQrBase64`. Any answer except an invite is refused |
| Android stand-in parser | runs in builds without the library | deleted with its seam. Without the library every link is refused |
| Board event `provenance` | the Rust wire projector drops it, so both apps read the raw JSON again | `untrustedSource` on `ProjectedBoardEvent`. Every kind except `trusted` counts as untrusted, also without a source |
| Board summary owner, member count, read-only, tombstoned | dropped by Rust | added to the `Summary` update |
| `leftAt`, `threadTitle`, `isResolved` on raw events, summary `title`, outcome `status` and `latestSeq`, snake_case input | read by the apps, absent from `goat2-contracts` board types | no longer read |
| iOS `LiveThreadBoardService` second projection | runs when `BoardProjectorHandle` refuses a snapshot, for example a closed enum value from a newer host | goes through the tolerant Rust wire projector |
| Board without `epoch` | Swift accepts, Rust refuses. The contract requires it | refused |
| Live `blocked` event without `urgent` | iOS shows it as urgent after a reload and not when it arrives live | urgent in both |

## Decisions
Made by the lane.

- Single items of a board answer (post result, plan, members, channels, summary) go through `wire_project_board_update_json` in an
  update envelope. That needs no new export, and the apps map only canonical field names.
- Without the core, pairing links are refused and boards are not projected. Nothing throws past the callers that already handle it.
- The base64url helpers and `normalizeRelayOrigin` stay. Key handling and relay validation use them, not only link parsing.
- The scan rules of `QRPairingPayloadValidator` (trusted hosts, repeated parameters, localized reasons) stay in the app.
- Tests that need the core are named in `apps/mobile-ios/Tests/rust-list-tests.txt` and `rustListTestPatterns`.

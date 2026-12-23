# Bot cross-thread messages: shared contracts, host metadata and client projection

## Goal

A message one thread or bot sends to another can be shown as "to whom, saying what" on every client, after a reload and
with the tool output omitted. A received message can be shown with its sender and without the host's sender note. Web and
native screens are separate lanes. This entry covers contracts, the host result, the stored line and the client core.

## Baseline & Audit Evidence

Baseline `3a9bd6149d` (`goat2`, 2026-12-23). Findings were read in the code at that commit.

- `thread.send` answers ids only (`crates/goat2-host-mcp-dispatch/src/core/mcp_ops/thread_send.rs`), and the stored line
  keeps `threadId`, `messageId` and `host` (`crates/goat2-contracts/src/tool_output.rs`).
- The engines keep a `goat_call` input as `{path}` only (`crates/goat2-engine-codex/src/items.rs`), so the message text is
  usually not on the stored call. The preview has to come from the host's result.
- The TypeScript readers take `messageId` and `host` from the first `threads` row when there is one
  (`packages/shared/src/turnThreadTargets.ts`). A row that lacks them would break the jump to the sent message.
- `strip_internal_envelope` returns the whole sender note as the body when a message has no text, and it does not match an
  id or machine name that contains an escaped quote (`crates/goat2-client-core/src/internal_delivery.rs`).

## Plan

Work class C4 (wire and disk contracts, secret redaction).

| Behaviour | Contract | Host and store | Client core | UniFFI |
|---|---|---|---|---|
| Who a send reached | `CompactThreadEntry` `title`, `threadKind`, `botId`, `botName` | `thread_send.rs` adds `title`, `targetKind`, `targetBotId`, `targetBotName`. `blob.rs` writes the row | `TurnThreadTarget` `target_bot_id`, `target_bot_name`, `target_is_bot` | `FfiTurnThreadTarget` |
| What it said | `CompactThreadEntry.messagePreview`, at most 160 characters on one line | `thread_send.rs` redacts, then shortens. `blob.rs` does both again before the line is written | `TurnThreadTarget.message_preview` | `FfiTurnThreadTarget` |
| A mentioned bot stays a bot | `ComposerContextRecord::Thread` `botId`, `botName` | Stored with the input, no routing change | `ComposerContextRecordInput` `bot_id`, `bot_name` | `FfiComposerContextRecordInput` |
| Who sent a received message | none | Engine text and its sender note stay as they are | `InternalDeliveryClassification` `sender_bot_id`, `sender_bot_name`, `sender_is_bot` | `FfiInternalDeliveryClassification` |

## Decisions

- Redaction runs on the whole text and shortening runs after it. The other order could cut a token so the rules no longer
  recognise it.
- The row is written for GOAT's own `thread.send`, recognised by name. A tool that another server qualifies gets none. A
  server someone named `goat-x` would match, and what is kept is redacted and bounded in any case.
- The row also carries `messageId`, `host` and `peerNodeId`, for the readers named above.
- Only a thread of kind `bot` is reported as a bot. A worker that a bot started keeps its `botId` on the card and is not one.
- `sender_bot_*` comes from what the client knows about the sender's thread, passed in with the message. It is never read
  from the message text, which an agent can write as it likes.
- Adding fields to `ComposerContextRecord::Thread` breaks every Rust literal of it. The coordinator approved replacing
  those literals in `goat2-host-screen`, `goat2-host-peer`, `goat2-host-core` and `goat2-host` with a constructor
  (2026-12-23). No production line is added in the last two.

## Plan audit

Round 1, independent reviewer, 2026-12-23. FAIL with two P1 and six P2. Both P1 were confirmed in the code and folded in.

- P1. The shared rules do not know a registered secret that has no recognisable shape, so a cut one could stay in the
  preview. The preview now goes through the host's whole redaction (`McpHost::redact_text`) before the cut.
- P1. A caller that may send but not read other threads would have learned the target's title and bot. Those keys now need
  the permission `thread.read` needs. The preview stays, because it is the caller's own text.
- P2, folded in. The host's preview wins over the call's own text in the client core. The sender the host recorded wins
  over a sender note written in the message. Per-thread server names and `goat_call` by tool name are recognised.
  `botId` and `botName` are validated. New UniFFI input fields have defaults.
- Verification floor for this C4 change: the suites of the five crates, compile of every crate with a changed literal,
  the generated contract drift test, negative tests for a restricted caller, a foreign server and a failed send, and an
  independent review of the final diff.

## Known limits

- A send to another machine carries the preview only. The peer's receipt has no title or bot, and the code that writes it
  is in `goat2-host-core`.
- A `waitForReply` result over 16 KiB keeps no compact metadata at all, as before, so it gets no row.
- A send that waits for a person's approval answers before anything is delivered and gets no row.
- A keyed retry previews the retry's text. It differs from the delivered one only when the caller changed it.

## Diff review

Round 1, independent reviewer, 2026-12-23, on `bb7d1befcf` against `bb37e4840f`. PASS with no P0, P1 or P2 and five P3.

- Fixed. The comment on `is_thread_send_tool_call` promised more than matching by name can give.
- Open. A sender note in a message that repeats the recorded thread id can still set the shown machine and label, and a
  first line such as `[Name → X]` sets the label, as before this change. It cannot set `sender_bot_*`.
- Open. The `thread.send` guide in the tool catalog does not list the new result keys.
- Open. The store refuses an unknown row status by name but not an unknown `threadKind`. Nothing writes one today.
- Open. No test takes a registered secret in a title or bot name through the host's append, or a `waitForReply` result into
  a row.

## Active Branches/SHAs

| Branch | Scope | Tip |
|---|---|---|
| `feat/bot-cross-thread-ux-core` | This entry | Reviewed at `bb7d1befcf`, then rebased without conflicts onto `b1ce71ef16` (2026-12-23). After the review only this entry and one code comment changed. |

## Verification Proofs

On `57be568b64` (base `b1ce71ef16`), 2026-12-23, Linux. Only this entry changed after that commit.

| Command | Result |
|---|---|
| `cargo test -p goat2-contracts -p goat2-thread-store -p goat2-client-core` | 2307 passed, 0 failed, 2 ignored |
| `cargo test -p goat2-client-ffi` | 584 passed, 0 failed |
| `cargo test -p goat2-host-mcp-dispatch --lib` | 693 passed, 0 failed, 1 ignored |
| `cargo test -p goat2-host-screen --lib binding_hints` | 4 passed |
| `cargo test -p goat2-host-peer --lib` | 88 passed |
| `cargo test -p goat2-host-core --lib -- owner_context_mentions remote_dispatch_security` | 4 passed |
| `cargo clippy --all-targets -- -D warnings` on every crate above and `goat2-host` | clean |
| `cargo fmt --check`, `pnpm check:ratchets`, `pnpm check:parity`, `scripts/check-layers.py` | passed |
| `node scripts/check-discipline.ts origin/goat2 HEAD` | 0 findings |

One earlier run of the UniFFI suite, on `bb7d1befcf`, failed
`background_time_expiring_ignores_concurrent_phase_and_preceding_resign_under_exclusive_lock`. The file is not part of this
change. The same binary then passed 20 of 20 runs of that test and 8 of 8 runs of the file, and the run above passed.
The test depends on thread timing under a database lock.

NOT RUN: the `goat2-host` integration suite (its changed tests compile under Clippy), Swift and Kotlin builds, the web
tests, a live host and the full CI lanes.

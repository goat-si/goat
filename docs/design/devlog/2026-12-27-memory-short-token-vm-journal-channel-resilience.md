# Memory short-token, SQLite journal, and channel resilience

## Goal
Short bot-notes queries recall one- and two-character terms with strict bot and scope isolation. Telegram outbox replies wake promptly after polling recovery. Slack lookup failures distinguish transient transport errors from permanent authorization failures. Discord quote references refresh after edits, and reconnect attempts remain visible in connection snapshots.

## Baseline & Audit Evidence
Baseline `7a4540fd70c87c87047fc1d4c24f135d8d3e509d`, observed from the lane starting point on 2026-12-27.

- Observed in `crates/goat2-host-memory/src/memory/bot_notes/index.rs` before the fix. FTS query construction dropped terms shorter than three characters and returned no FTS candidates when all terms were short.
- Observed in `crates/goat2-host-kit/src/sqlite_journal.rs` and `crates/goat2-host-kit/src/sqlite_journal/shared_fs.rs` before the fix. The shared-filesystem journal guard was already used by both bot-notes and artifact-store openers, with classifier coverage for `fakeowner`, `grpcfuse`, `osxfs`, and local filesystem types. No duplicate journal implementation was added.
- Observed in `crates/goat2-host-channels/src/unified_runtime_telegram.rs` before the fix. Telegram polling had no reconnect callback to wake the outbox worker.
- Observed in `crates/goat2-host-channels/src/discord/gateway.rs` before the fix. `MESSAGE_UPDATE` was parsed as an unrelated event and quoted references had no refresh cache.

## Decisions

- Added a bounded escaped `LIKE` fallback over `bot_note_rows`, filtered by both `bot_id` and `scope`, and merged its candidate rank with trigram FTS candidates.
- Reused the existing shared-filesystem journal guard instead of introducing a second classifier in host-store or host-memory.
- Added an additive optional `reconnectAttempts` contract field and refreshed generated TypeScript and schema artifacts.
- Kept the existing Telegram polling API and added a reconnect-aware wrapper so existing callers retain their behavior.
- Discord quote text remains in the channel message path because the packet forbids production edits under `crates/goat2-host-core/src`.

## Active Branches/SHAs
| Branch | Owner | Scope | Tip |
| --- | --- | --- | --- |
| `fix/memory-short-token-vm-journal-and-channel-resilience` | S2-C3a | memory, store audit, channels, additive contracts | `15c1269a78b4c1f962f004eb3eab2f319132c82f` |

## Verification Proofs
- `cargo test --locked -p goat2-host-memory` -> 461 passed, 1 ignored.
- `cargo test --locked -p goat2-host-store` -> 169 passed, 3 ignored.
- `cargo test --locked -p goat2-host-channels` -> 530 unit tests passed, plus 1 native Slack integration test and 3 upload-guard tests.
- `CARGO_BUILD_JOBS=1 cargo test --locked -p goat2-contracts` -> 299 unit tests passed, generated contract tests passed, integration tests passed, and doctests passed.
- `CARGO_BUILD_JOBS=1 cargo clippy --locked --all-targets -p goat2-host-memory -p goat2-host-store -p goat2-host-channels -- -D warnings` -> passed.
- `cargo fmt --all -- --check` -> passed.
- `node scripts/check-discipline.ts 7a4540fd70c87c87047fc1d4c24f135d8d3e509d HEAD` -> 0 findings.
- `git diff --check 7a4540fd70c87c87047fc1d4c24f135d8d3e509d HEAD` -> passed.
- `pnpm check:ratchets` -> failed on the pre-existing `rust-file-lines-over-1000` count, 119 against ceiling 118. No ceiling was raised.
- `NOT RUN: full workspace cargo test and full workspace clippy.`
- `NOT RUN: post-merge opposite-OS host check.`

## Open Gaps
- Independent Terra xhigh review round 1 found two P1s and round 2 found one P1. All three findings were fixed. No third review round was started because the lane policy caps review at two rounds. The final Slack lookup fix was verified by an end-to-end regression test and clippy.
- The moving `origin/goat2` ref advanced after lane start. Its diff check contains an unrelated blank line in `crates/goat2-engine-cursor/Cargo.toml`. Pinned-base checks use `7a4540fd70c87c87047fc1d4c24f135d8d3e509d`.

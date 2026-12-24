# History backfill sanitizer (SN-H1)

## Goal

A stored log line reaches a client through `history_backfill` in the same sanitized form as through `read_page`,
on this host and when another machine's answer is relayed. Byte budgets and pagination stay exact.

## Baseline & Audit Evidence

Baseline `51d82f5052` (2026-12-22). Findings from reading the code, then observed with the red run below.

- The sanitizer in question is the GenUI card validator (`crates/goat2-host-kit/src/genui_sanitize`). It replaces an
  invalid `genui` or `interactive-card` block with a blocked notice and leaves valid cards unchanged. Secret
  redaction is a separate step that runs before events are stored, and this work does not change it.
- `read_page` sanitizes stored lines at `crates/goat2-host-ws/src/ws/replay.rs:48`.
- `local_history_backfill` (`crates/goat2-host-ws/src/ws/replay_gap.rs:284`) returned stored lines as they were. Both
  of its callers sent them on: `ws/connection/dispatch.rs:166` and the peer thread stream, `ws/peer/thread.rs:212`.
- New events are sanitized before they are stored (`crates/goat2-host-core/src/core/host_publish.rs:180`). The local
  exposure is therefore limited to lines stored before that step existed or written to the store another way.
- The relay had the same gap. `sanitize_wire_frame_value` (`genui_sanitize/mod.rs:454`) covered `page` but not
  `history_backfill`, so an answer from a peer without this fix reached local clients unsanitized.

## Decisions

- **Fix in the shared function.** `local_history_backfill` now calls `sanitize_log_line`, the per-line function behind
  `read_page`'s `sanitize_log_lines`. Both callers are covered, and `dispatch.rs` and `replay.rs` need no change.
- **Budget (lane decision).** A blocked notice can be longer than the block it replaces. Each line counts at its stored
  size, or at its delivered size when that is larger. A slice then stays within `maxBytes` as read and as sent, except
  for the existing rule that one oversized line is still sent alone. Lines the sanitizer leaves alone are not
  serialized again.
- **Relay.** `history_backfill` joins the frames whose `lines` are sanitized. This file was outside the lane's first
  scope and the coordinator approved it on 2026-12-22.

## Active Branches/SHAs

| Branch | Owner | Scope | Tip |
|---|---|---|---|
| `goat2_host_sn_h1_backfill_sanitizer` | lane Host-SN-H1-BackfillSanitizer | this fix | code `1995f52de7` on `51d82f5052`, then this entry |

## Verification Proofs

Observed on 2026-12-22, Linux x86_64, on the code of `1995f52de7`.

- Red, new tests on the old code: 4 failed. `read_page_and_history_backfill_sanitize_the_same_stored_lines` passed its
  `read_page` checks and failed on `history_backfill`. `relayed_page_and_history_backfill_lines_are_sanitized` passed on
  `page` and failed on `history_backfill`. The two `history_backfill_budget_*` tests failed on unsanitized lines.
- Green, `cargo test -p goat2-host-kit -p goat2-host-ws`: 1061 passed, 0 failed, 1 ignored.
- `cargo clippy -p goat2-host-kit -p goat2-host-ws --all-targets -- -D warnings`: exit 0, no warnings. Earlier attempts
  at this and at the first test build were killed for lack of memory on a shared machine, then passed with fewer jobs.
- `cargo fmt -- --check` on both crates: clean.
- Independent review of `1995f52de7` (`anthropic/claude-sonnet-5-6`, high effort, one round): PASS, no P0 or P1, four P3
  notes, listed under Open Gaps. The reviewer read the code and the test logs and ran no builds.
- `scripts/disk-preflight.sh`: exit 1. Free space was fine (162 GB) and the refusal came from the machine check, because
  kache is not installed there. Only builds of the two named crates ran, without kache.

NOT RUN: `pnpm check:ratchets` (no `node_modules` in the worktree), workspace-wide tests, macOS and Windows runs, a packaged app against a live host, a two-machine relay.

## Open Gaps

- A client connected through a host without this fix still receives unsanitized backfill lines until that host updates.
- P3: a line of several MB made of very many tiny invalid cards could pass the 8 MiB frame limit once sanitized, and the
  client could not page past it. `read_page` has the same frame limit.
- P3: an older owning machine applies `maxBytes` before this host sanitizes its answer, so a relayed slice can end up
  larger than `maxBytes`. The budget rule above holds for slices served locally.
- P3: the relay sanitizes every string in a line, including fields the local sanitizer skips, such as a file change's
  `diffStr`. Relayed `page` frames already behave this way.
- P3: no test sends `history_backfill` between two hosts. The relay test calls the frame filter directly, and the peer
  stream shares the tested local function.

# host-core Wave C: Slack channel runtime into goat2-host-channels

## Goal
Shrink `crates/goat2-host-core/src/channels/` by moving the pure and port-backed Slack channel code into the
existing `crates/goat2-host-channels` (layer 2), and split every production file over 1000 lines in both
places, with zero behavior change (PART_HOT W4 host-core structural de-bottlenecking, Wave C).

## Baseline & Audit Evidence
- Baseline `origin/goat2` `4e1fe424ac`; branch rebased onto `0f2ef3390c` (no upstream commit in between touched the
  channel files; observed with `git log 4e1fe424ac..origin/goat2 -- <channel paths>`).
- Observed at baseline: production files over 1000 lines in scope were
  `channels/slack_runtime.rs` (1252), `channels/slack_runtime/agent.rs` (2493) and the host-channels
  `slack/mod.rs` (1919). `node scripts/check-ratchets.ts`: rust-file-lines-over-1000 230/230,
  host-core-src-lines 169959/170313.
- Inferred from reading code: the runtime itself (bridges, leases, restarts, shutdown, the `slack_channel`
  command, inbound handoff, outbound scan, streaming watchers, card posting) needs `Host`, the actor and the
  thread store, and `crate::api` is goat2-host-ports (layer 4), so it stays in host-core.

## Decisions
- Moved to goat2-host-channels: `slack_helper.rs` (whole file, new dependency goat2-engine-sdk, layer 0);
  `slack_bridge.rs` (transport slot with `new/serves/close` in place of field access, token verifier, outbox
  post and `delivery_of`, inbound envelope parsing, conversation key, channel summaries, RFC 3339);
  `slack_agent/mod.rs` (agent surface state, stream coverage plan, `LiveText`, event conversation key) and
  `slack_agent/cards.rs` (request cards and click resolution).
- `card_of`/`question_of` take a `running` closure for the host's running item (still asked only on the
  question path, as before); `resolution_of` returns `ClickResolution`, which host-core converts field for
  field into `core::actor::Resolution`.
- host-core files split by section with `use super::*` children: `slack_runtime/{command,bridge}.rs` and
  `slack_runtime/agent/{events,requests,stream}.rs`. Re-exports keep every old path
  (`crate::channels::slack_helper` through the crate glob, `agent::<item>`, `flow::conversation_of`).
- host-channels `SlackChannelManager` methods split into `slack/manager_{connections,inbound,outbox}.rs`; the
  private helpers stay in `slack/mod.rs` where the children reach them.
- `AgentState`'s two former `cfg(test)` readers (`shown`, `card`) are plain methods now: host-core tests read
  them across the crate boundary.
- Ratchets locked: rust-file-lines-over-1000 230 -> 227, host-core-src-lines 170313 -> 168686.

## Active Branches/SHAs
| Branch | Owner (lane/thread) | Scope | Tip or landed SHA (date) |
|---|---|---|---|
| `goat2_host-core-wave-c-channels` | Wave C lane | channels extraction | see the PR head (2026-12-09) |

## Verification Proofs
On the rebased branch (2026-12-09, observed):
- `cargo test -p goat2-host-channels` -> 61 passed, 0 failed; `cargo test -p goat2-host-core channels` -> 38
  passed, 0 failed. Test attributes in both trees: 99 before, 99 after.
- `cargo clippy -p goat2-host-channels -p goat2-host-core --all-targets -- -D warnings` -> exit 0.
- `cargo fmt --all --check` -> exit 0.
- `node scripts/check-ratchets.ts` -> rust-file-lines-over-1000 227, host-core-src-lines 168686,
  crate-layer-violations 0/0, host-core-internal-deps 36/36.
- `python3 scripts/v1-lift.py --check` -> 0 problems; `node scripts/check-discipline.ts` -> 0 findings.
- A-Gate review (codex xai/grok-4.7, xhigh, read-only): no P0/P1; confirmed shutdown order in
  `TransportSlot::close`, the lazy running-item lookup, layering and old paths. Its P2 (`AgentState.inner`
  public) is fixed: the field is private again, callers go through `lock()`.

## Open Gaps
- host-core-src-lines dropped by 1273, below the hoped 2000-3500: the rest of `channels/` is Host glue. A
  further cut needs a host port for thread creation, the actor and the thread store (a Wave D design).
- `docs/lanes/PART_HOT_W4.md` still lists `channels` at its pre-wave size; refresh it with the next W4 tally.

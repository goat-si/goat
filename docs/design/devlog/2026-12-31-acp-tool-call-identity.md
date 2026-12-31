# ACP tool call identity for approvals

## Goal
Tighten how a GOAT tool call from an ACP agent is identified for approvals, and show on the card what a call
runs when GOAT is not sure which tool it is.

## Baseline
`goat2` at `132cc55806fdb277d27c56c77ea4beebf921487d`, checked again on
`b52ce2dfea8177fa05925edc542fddb1d9e8990c`.

## Decisions
- Two questions, two owners. `crates/goat2-engine-acp/src/mcp_tool.rs` reads a call to show it, as before.
  `crates/goat2-engine-acp/src/mcp_report.rs` reads it to decide, per agent (`AcpFlavor::mcp_report`).
- When GOAT is not sure, the person is asked. An explicit deny still holds.
- The card of such a call shows the command or the file, and offers no choice that lasts for the session.
- What a `goat_call` runs is checked as the tool it routes to, by path or by tool name.
- The test rows for Antigravity follow what agy 1.6.5 sends. It adds a `toolSummary` field to the tools it lists
  by name.

## Proof
Observed on the branch, macOS:
- `cargo test --locked -p goat2-engine-acp`: 1397 passed, 0 failed, 2 ignored.
- `cargo clippy --locked -p goat2-engine-acp --all-targets -- -D warnings`, `cargo fmt --all -- --check`,
  `node scripts/check-ratchets.ts`,
  `node scripts/check-discipline.ts origin/goat2 HEAD` and `python3 scripts/check-layers.py --manifests`: clean.
- `cargo check --locked -p goat2-host-engines -p goat2-host-cloud`: clean.

NOT RUN: `cargo test --workspace`, Linux and Windows, CI, a live turn with a real agent.

## Open
More agents can get a report of their own later.

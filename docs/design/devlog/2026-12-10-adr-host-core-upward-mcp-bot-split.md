# ADR: host-core upward split of the MCP host halves and the bot services

## Goal

A compiler-checked design for moving `mcp/` and `bot/` out of `crates/goat2-host-core` upward, with no crate
cycle and no oversized trait, plus a slice plan (S1-S4) that implementation lanes can run as written. Docs only:
`docs/design/adr-host-core-upward-mcp-bot-split.md`, its audit file and the probe script. No production code changes.

## Baseline & Audit Evidence

- Baseline `origin/goat2` `e5d3e47385a` (2026-12-10). Observed: `cargo check -p goat2-host-core --lib` clean
  (Linux) before the probes.
- Observed (ratchet rule, `measurePartHotW4`): host-core 152,045 production lines (ceiling 152,090); `mcp/` 34,404
  (86 files, 68 production); `bot/` 19,258 (50 files, 34 production). Both folders removed whole would leave 98,383.
- Observed (compiler probes, `docs/design/adr-host-core-upward-probe.py`): 231 lines in 45 files reach into `mcp/`
  (+43 through re-exports); 404 lines in 82 files reach into `bot/`; `bot/` reaches `mcp::remote_dispatch` at 21
  lines, so the two folders form a cycle; `remote_dispatch` is used by code that stays at 46 items, 74 sites, 19 files.
- Observed: the chosen MCP cluster has 52 back-reference lines (2 genuine: `mcp/remote_dispatch/remote_surface.rs:151`,
  `:169`); the bot move set has 157 (each mapped to one of 32 hook methods, a move down or the kernel).

## Decisions

- Two crates above host-core: `goat2-host-bot` (layer 6) and `goat2-host-mcp-dispatch` (layer 7); facade 6 -> 8,
  parity 7 -> 9. Extending `goat2-host-mcp` is a cycle: host-core depends on it (`crates/goat2-host-core/Cargo.toml:58`).
- `remote_dispatch` (+ attachments, 20.6k lines), the bot policy kernel (3.7k) and 23 shared `Host` helpers (1.7k)
  stay in host-core. Result: about 110.7k lines, not ~85k; 98.4k is the ceiling for moving mcp and bot at all.
- Hook traits live in host-core (they take `&Host`), not in `goat2-host-ports` (layer 4): `BotTurnHooks` 12 methods,
  `BotGuardHooks` 9, `BotServices` 8, a 3-method `RemoteLaneHold` guard, `PeerToolSurface` 1. `McpHost` moves as a newtype `McpSurface(Host)` because
  of the orphan rules.
- Slices are line-neutral or negative in host-core, because `host-core-src-lines` has 45 lines of headroom and the desk
  lowers ceilings after every train: the traits land with the move that pays for them (S2, S4).

## Branch & Commits

- Branch `goat2_adr-host-core-upward-mcp-bot-split` from `origin/goat2` `e5d3e47385a`.

## Verification

- Observed: `python3 docs/design/adr-host-core-upward-probe.py paths` -> 5,101 paths; the four `backrefs` and two
  `needs` runs reproduce every count in the ADR; the audit file is their unedited output.
- Review round 1 (independent, high effort) on `6aa7381205`: BLOCK with three P1s, all in the probe or the slice
  acceptance (ignored `pub(super)` / `pub(in ..)`; a failed build read as zero edges; the `inner` count matched any
  variable named `inner`, and S3 asked for zero reads before S4's accessors) and two P2s (S2 clippy named the S4
  crate; restore could overwrite concurrent edits). Fixed in the probe and ADR §2, §7; every probe rerun. Only the bot
  move set's back-references changed, 142 -> 157 (15 field and method lines the single pass never checked).
- Review round 2 (final) on `f2e1d01687`: round-1 fixes confirmed; 65 citations and all 157 A4 lines checked. Two P1s
  (`RemoteLaneHold` drop contract dropped the sent-but-unanswered state; S2's gate did not stage the rewrite of the 268
  `inner` reads) and one P2 (probe wrote before registering). Fixed forward; no third round (owner rule).
- NOT RUN: builds of the proposed crates; rebuild timing; the probes on macOS, Windows and test targets.

## Open

- S1-S4 implementation lanes, strictly in order (ADR §7).


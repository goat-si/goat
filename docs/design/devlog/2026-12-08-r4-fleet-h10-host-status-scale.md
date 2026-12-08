# R4-FLEET-H10: host.status ranking and tiered byte budget at 100 machines

## Goal
An agent that calls `host.status` on a fleet of 100 machines sees every machine, sees the machines that matter
(the local host, machines with work or waiting on a person, the best placement candidates) first and in full detail,
and still sees name, reachability, work counts, free disk and load for the rest, inside the caller's MCP byte cap
(32 KiB default, 8 KiB Antigravity). `environment.usage { fleet: true }` picks its 32 live members by work, not by
node-id order.

## Baseline & Audit Evidence
Baseline `569536851` (goat2, 2026-12-08). Inferred from reading code unless marked.

- The lane brief predates `371096d00` (F5 in docs/lanes/goat2_fleet_scale_100.md): `host.status` already queries the
  busiest (or placement-eligible on cached status) 32 members live and lists the other 68 as `not_queried`
  (crates/goat2-host-core/src/mcp/host_status.rs:58-92, :365-369). No host is dropped; `notQueriedHosts` counts the
  listed ones. The 32-host truncation by node-id order at crates/goat2-host-core/src/core/mcp_ops/environment.rs:212-215
  is the `environment.usage` fleet rollup (F6 "usage.status rollup later"), not `host.status`.
- Remaining `host.status` gaps:
  1. The MCP-edge compaction (crates/goat2-host-ports/src/mcp/outbound.rs:117) is all-or-nothing: once over the cap,
     every entry drops to the same tier, the local host and the recommended placement host included. At 8 KiB and
     100 hosts every entry is an id only (no name, no disk, no load).
  2. Its summary and minimal tiers drop free disk and load, the two numbers "which host is free" needs.
  3. The final `hosts` order is the fan-out plan order (cached status), never re-ranked on the live answers:
     an unreachable queried member can sit above a reachable one with work.
- GOAT 1 compacts by byte budget instead of dropping hosts (v1 apps/server/src/mcp/hostStatusBudget.ts:16-44, as cited
  by the fleet doc; that source is not in this repository).

## Decisions
- **Rank the answer** (host_status.rs, after the fan-out, before the response): local first; then live reachable
  members with work (running + waiting, most first); then, with `placement`, the live eligible ones in the ranker's
  order (recommended first); without it, idle reachable ones by headroom (lowest load per core, then most free
  disk); then other reachable ones (skipped by placement); then unsupported/unreachable; then `not_queried` members
  (last known work first). Ties by host id. Every rank key is deterministic.
- **Tiered compaction** (outbound.rs): tiers full > summary > minimal > id. Find the richest tier that fits for
  every host (today's behaviour), then upgrade entries top-down in answer order to the richest tier that still fits.
  The answer order carries the priority, so the top hosts keep full detail and the tail stays visible. Byte
  accounting uses each entry's serialized size (array elements serialize independently), and the final result is
  re-measured; a mismatch falls back to the uniform tier.
- Summary and minimal tiers keep `freeGb` (disk available, GB, 1 decimal) and `loadPerCore` (2 decimals) when known.
  Id tier unchanged. Notes `omittedMetrics` / `hostsCompact` appear when any entry is below full / at id.
- Wire compatibility: no field removed from a full entry; single-host and `local: true` answers never compacted;
  `notQueriedHosts` unchanged.
- `environment.usage { fleet: true }`: members sorted by last known work (cached host status, most first, then device
  id) before the 32 cap; `omittedHosts` stays accurate. Listing omitted members needs a contract field (not here).

## Verification plan
Red first: outbound test with the real fan-out shape (local + 32 full entries with the real capability list + 67
listed) at 8 KiB and 32 KiB asserting the local and top-ranked hosts keep detail and every host keeps `freeGb` where
the budget allows; host_status ranking test with working/best placement hosts at the tail of id order; usage member
ranking test. Gates: `cargo test -p goat2-host-core --lib`, `cargo test -p goat2-host-ports --lib`, clippy on both,
`cargo check --workspace --tests`, `cargo fmt --all --check`, `pnpm check:ratchets`, `node scripts/check-discipline.ts`,
`python3 scripts/check-layers.py --manifests`.

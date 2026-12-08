# R4-FLEET-H10: host.status ranking and tiered byte budget at 100 machines

## Goal
An agent that calls `host.status` on a fleet of 100 machines sees every machine, sees the machines that matter
(the local host, machines with work or waiting on a person, the best placement candidates) first and with the most
detail, and still sees name, work, free disk and load for as many of the rest as the caller's MCP byte cap allows
(32 KiB default, 8 KiB Antigravity). `environment.usage { fleet: true }` picks its 32 live members by work, not by
node-id order.

## Baseline & Audit Evidence
Baseline `569536851` (goat2, 2026-12-08). Inferred from reading code unless marked.

- The lane brief predates `371096d00` (F5 in docs/lanes/goat2_fleet_scale_100.md): `host.status` already queries the
  busiest (or placement-eligible on cached status) 32 members live and lists the other 68 as `not_queried`
  (crates/goat2-host-core/src/mcp/host_status.rs:58-92 at the baseline). No host was dropped; `notQueriedHosts` counts
  the listed ones. The 32-host truncation by node-id order in crates/goat2-host-core/src/core/mcp_ops/environment.rs
  (baseline :212-215) is the `environment.usage` fleet rollup (F6 "usage.status rollup later"), not `host.status`.
- Remaining `host.status` gaps at the baseline:
  1. The MCP-edge compaction (crates/goat2-host-ports/src/mcp/outbound.rs:117 at the baseline) was all-or-nothing:
     once over the cap every entry dropped to the same tier. Observed (red run of the new tests against the baseline
     function): at 8 KiB, 0 of 100 hosts kept a name, free disk or load (all ids only); at 32 KiB, every host at the
     minimal tier with no free disk or load; 300 hosts at 8 KiB serialized to 14,674 B, so the generic truncation
     envelope replaced the whole answer.
  2. Compact tiers dropped free disk and load and ignored threads waiting on a person (`metrics.threads.waiting`).
  3. The `hosts` order was the fan-out plan order (cached status), never re-ranked on the live answers.
- GOAT 1 compacts by byte budget instead of dropping hosts (v1 apps/server/src/mcp/hostStatusBudget.ts:16-44, cited
  by the fleet doc; that source is not in this repository, so not compared line by line).

## Decisions
- **Rank the answer** (`rank_entries` in crates/goat2-host-core/src/mcp/host_status.rs): local first; with `placement`
  the eligible hosts in the ranker's order (so `hosts` agrees with `placement.recommended`), without it the live hosts
  with work (running + queued + needs you, most first) then idle live hosts by headroom (lowest load per core, then most
  free disk); then other live hosts by work; then unsupported/unreachable; then `not_queried` members (last known work
  first). Ties by host id; nothing depends on answer arrival order.
- **Listed members keep their last known headroom**: `listed_entry` adds `freeGb`, `loadPerCore` and `needsYou` from
  the cached status (plan audit P1).
- **Tiered compaction** (new crates/goat2-host-ports/src/mcp/host_status_budget.rs, re-exported as
  `outbound::compact_host_status`): tiers full > detail (full without the protocol capability list, a count instead,
  and without relay telemetry) > summary > minimal (host, name, reachability, running/waiting/needsYou, freeGb,
  loadPerCore) > id. The richest tier every host fits at is the base; at id tier the placement block keeps its
  recommendation and top 5. Then upgrades in answer order: every host to minimal, the top four to detail, every host
  to summary, then detail, then full; a pass stops at the first host that does not fit, so detail never grows down
  the list. Byte accounting: the base answer already carries every notice, and an upgrade changes one compact JSON
  array element (or drops a notice), so the sum never under-counts; the result is measured again and upgrades are
  given back from the tail if it ever disagrees.
- **Id tier**: a host known to be idle (counts reported and zero, needs you included) that is reachable, or inside the
  closing run of `not_queried` entries, is the bare id string; `notQueriedFrom` gives the index where that run starts
  (review P1). Counts are known only when both running and needsYou are reported; otherwise every compact tier marks
  the entry `countsUnknown: true` (never a bare id, never read as idle), as for a never-seen listed member or an
  unreachable one without a cached status (review round 2 P1).
- **Overflow**: if id-only entries plus the trimmed placement still do not fit, the lowest-ranked hosts are left out and
  counted in `omittedHosts` (`notQueriedFrom` is dropped if the whole listed run was cut), instead of the generic
  truncation envelope replacing the answer (plan audit P1).
- `environment.usage { fleet: true }`: members ordered by last known work (`order_members_by_work`, needs you included)
  before the 32 cap; `omittedHosts` unchanged. Listing the omitted members needs a contract field (not here).
- Wire compatibility: full entries gain only `needsYou`/`freeGb`/`loadPerCore` on listed members (`waiting` keeps its
  meaning: admission queue, or needs you on a host without admission counts); single-host and
  `local: true` answers are never compacted; compacted answers gain `notQueriedFrom`, bare id strings and, past the id
  budget, `omittedHosts`/`omittedHostsNote`. No in-repo parser of compacted `hosts` entries was found (plan audit and
  review both searched apps/, packages/, crates/).

## Audit & review
- Plan audit, codex gpt-6.1-terra xhigh: two P1 (listed entries discarded cached headroom; overflow past the id tier
  fell to generic truncation) and two P2 (placement order vs busy-first; notices in byte accounting): all four fixed.
- Code review round 1, codex gpt-6.1-terra xhigh at `a4d3329fc`: P1 needs-you ignored by compact tiers (a waiting host
  could render as an idle bare id); P1 live and listed hosts indistinguishable as bare ids; P2 usage ordering ignored
  needs you; P2 a single entry larger than the cap still falls to generic truncation. First three fixed with tests;
  the last is fix-forward (an id-only entry is about 50 B, far under any cap).
- Code review round 2 (final), codex gpt-6.1-terra xhigh at `dfd6bb053`: round-1 P1s confirmed fixed; new P1: an
  object entry without counts (never-seen listed, unreachable without cache, needsYou unreported) read as idle under
  the "absent means 0" notice; P2: listed `waiting` fallback changed meaning. Both fixed with tests in `9cef1b1dd`
  (`countsUnknown`; `waiting` restored) and desk-checked; no round 3 (AGENTS.md review rules). Fix-forward: for a
  listed member of a host without admission counts, the ranking counts needs-you twice (once as `waiting`, once as
  `needsYou`); ranking only, never shown.

## Verification (observed on this branch)
- `cargo test -p goat2-host-ports --lib`: 113 passed. Measured: 100 hosts at 8 KiB 114,461 B -> 8,130 B with the top
  23 hosts keeping name, work, free disk and load and all 100 listed (baseline 0 with any of those); at 32 KiB
  32,564 B with the top 4 at detail, 43 at summary, 53 at minimal, all with free disk and load (baseline: none with
  free disk or load); 300 hosts without reported counts at 8 KiB: 108 kept and 192 counted in `omittedHosts`,
  8,157 B (baseline 14,674 B, generic truncation).
- Red runs: the 8 KiB, 32 KiB and overflow tests fail against the baseline function; the two ranking tests fail with
  `rank_entries` disabled (answer `local, m000, m001, ...` against `local, m099, m098, m097, m090, m096, m039`).
- `cargo test -p goat2-host-core --lib`: 1345 passed, 1 failed, 3 ignored. The failure,
  `control::tests::setting_descriptors_match_all_host_settings_fields_with_zero_drift` (41 descriptors, test expects
  40), is in settings code this branch does not touch and is unchanged on origin/goat2 `6cc02e892`: base red, not this
  change.
- `cargo clippy -p goat2-host-core -p goat2-host-ports --tests --no-deps -- -D warnings`, `cargo check --workspace --tests`,
  `cargo fmt --all --check`, `pnpm check:ratchets`, `node scripts/check-discipline.ts`,
  `python3 scripts/check-layers.py --manifests`: pass.

NOT RUN: a real 100-machine fleet (synthetic fixtures only); Windows/macOS builds; an end-to-end MCP call through
`goat2-host-mcp` with the Antigravity cap (the edge call sites are unchanged and call the same function).

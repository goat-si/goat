# Satellite crates: production unwrap/expect burn-down and >1000-line splits

## Goal

Remove production `unwrap()`/`expect()` panics and split every production `.rs` file over 1,000 lines in seven
satellite crates (`goat2-host-worktree`, `goat2-host-checkpoint`, `goat2-host-memory`, `goat2-host-assets`,
`goat2-mesh`, `goat2-control`, `goat2-thread-store`) with zero behavior change, without swallowing a real
error, and without touching `scripts/ratchets.json` (the coordinator lowers ceilings after merge).

## Baseline & Audit Evidence

- Baseline: `origin/goat2` `e5d3e47385a` (2026-12-11).
- Observed: none of the open PRs at the time (#5082, #5085, #5086, #5089, #5090, #5091, #5093) touched the seven
  crates (`gh pr view <n> --json files`).
- Observed: the repo has no `prod-unwrap` ratchet. Sites were counted with the ratchet's own
  `isProductionRust` and `rustProductionMask` (`scripts/lib/ratchet-source.ts`), matching `.unwrap()` and
  `.expect(` after masking comments, strings and `#[cfg(test)]` mod/fn items. Items under
  `#[cfg(any(test, feature = "test-support"))]` and statement-level `#[cfg(test)]` are not masked and are counted.
- Baseline count: 228 sites (50 `unwrap`, 178 `expect`) in 258 production files: control 8, host-assets 89,
  checkpoint 5, memory 22, worktree 60, mesh 37, thread-store 7.
- Only six production files in these crates exceeded 1,000 lines: `goat2-control` `src/state.rs` (1863),
  `src/node.rs` (1640), `src/transport.rs` (1508); `goat2-thread-store` `src/store.rs` (2120), `src/blob.rs`
  (1441), `src/fold.rs` (1414). The other >1000-line files are `tests.rs` files the ratchet already excludes.

## Decisions

- Lock poisoning uses the repo idiom `unwrap_or_else(PoisonError::into_inner)`
  (`crates/goat2-engine-api/src/spawn_guard.rs`) only where a panicking holder cannot leave torn state
  (`Mutex<()>` guards, single map/set edits, counters, caches, diagnostic buffers). Where it could (asset index
  and upload-record file sequences that have an error channel), the lock fails closed with the crate's storage
  error instead.
- Invariants ("checked above", "just inserted") are carried by the type (`let-else`, entry APIs, `find_map`),
  never by an invented default.
- Literal regexes compiled once in `LazyLock` stay: their callers return `()`/`bool`, so the only alternative
  is a fallback that would skip the match (for redaction, a leak).
- Locks over secret-redaction state (`goat2-host-worktree` prepare/setup/setup_script) and cleanup flights
  (`storage.rs`), and upload-record locks in APIs without an error channel, stay: recovery could expose partial
  state and failing closed needs a cross-crate error contract.
- Public signatures stay: `goat2_control::ControlNode::start` (openraft `Fatal` has no config variant; timings
  only come from the `direct`/`relay`/`for_voter_paths` presets), `ControlEntry::new`, `encode_snapshot`
  (review round 1 rejected gating it behind `cfg(test)`), and `goat2_mesh::live_heads_hash` (a fleet wire hash).
- `goat2_mesh` `OpError` keeps its variants; an unserializable op reports `OpError::Invalid`.
- HMAC constructors in `goat2-mesh` `pen/invite.rs` and `pen/service.rs` use a block-size zero-padded key,
  which RFC 2104 defines as identical to the short key; the existing Go vectors pin the outputs.

## Active Branches/SHAs

| Branch | Owner (lane/thread) | Scope | Tip or landed SHA (date) |
|---|---|---|---|
| `goat2_hygiene-rust-unwrap-1000l-satellites` | hygiene lane | all seven crates | see the PR head (2026-12-11) |

## Verification Proofs

- Count after: 50 sites (10 `unwrap`, 40 `expect`): control 3, host-assets 17, checkpoint 0, memory 12,
  worktree 16, mesh 2, thread-store 0; no production file over 1,000 lines remains in these crates.
- `pnpm check:ratchets`: `rust-file-lines-over-1000` 130 / 136 (6 earned), `scripts/ratchets.json` unchanged.
- Red-first tests, each failing on the code before its fix: `goat2-control` poisoned line registry;
  `goat2-host-worktree` poisoned snapshot lock; `goat2-mesh` poisoned dial gate (`connect.rs:169 dial gate:
  PoisonError`); `goat2-thread-store` unrepresentable RFC 3339 year; `goat2-host-assets` 15 red-first commits (poisoned
  icon, surface, claims, render-record, index, upload-record, lock-registry, publish, rendezvous, binding and
  cleanup locks, and an oversized literal search query that exceeded the regex size limit).
- `goat2-host-memory` `pressure_tests::red_first_l1_write_triggers_a_pressure_dream` failed once under load
  (left 2, right 1): the admission stamp is written before the dream writes, so the test now waits for the write.
- Gate commands and results for the PR head are in the PR body.

NOT RUN: full workspace `cargo test`, other-OS runs, load/flake proofs (not allowed on this machine class).

## Open Gaps

1. 25 residual lock sites need a decision on an error channel (`goat2-host-assets` uploads APIs) or a
   redaction-state design that tolerates a panicking writer (`goat2-host-worktree`).
2. 5 public-signature sites need a compatibility decision with their consumers (`goat2-host-mesh`).
3. 20 literal-regex sites could move to a compile-checked construction if the workspace adopts one.

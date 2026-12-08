# PART_HOT W4 design: Inner domains, host-core split limits, forge-helper v1 copy, web v1 seam

## Goal

Measure, at `origin/goat2` `9a3113c5b50`, the two drags left after PART_HOT W3 (`Inner` in `goat2-host-core`, and the
`apps/forge-helper/v1` copy plus `apps/web/src/v1` seam leaks), decide what pays, and write the lanes. Docs only.

## Evidence

- Design: [PART_HOT_W4.md](../../lanes/PART_HOT_W4.md); every number reruns with
  [PART_HOT_W4_measure.py](../../lanes/PART_HOT_W4_measure.py) (`inner`, `couple`, `locks`, `modules`, `deps`, `tests`,
  `forge`, `seam`).
- Observed: `Inner` 156 fields (108 at W2's `513b52078b8`), 61 `Mutex`/`RwLock` fields, 91 `pub` fields; all 15
  cross-domain lock pairs taken in one function sit in a 10-lock shutdown-fence cluster.
- Observed: host-core 171,232 production lines; 17,183 sit in files that name no `Host`/`Inner`/core/mcp/bot; about 7.6k
  can move below host-core without ports. 988 of 1,485 host-core tests are in files that build a whole `Host`.
- Observed: 266 of the helper's 314 lifted files are byte-identical to `packages/v1`; 44 verbatim files import adapted
  siblings by relative path (82 imports), which is why the whole tree was copied.
- Observed: 53 GOAT 2 files import `apps/web/src/v1` internals (34 production); 12 of them only the solar barrel.
- Two read-only Grok 4.7 research passes (Inner inventory, web seam) matched the counts; two more hit rate limits (429)
  and were redone by script.
- Grok 4.7 review r1: CHANGES (P0 1, P1 1, P2 4, P3 10). P0: the facade reads 11 `Inner` fields in `server.rs`, so A0 now
  moves it onto methods first. P1: F1 no longer copies the 19 bridge files. All P2/P3 folded in.

## Decisions

- Stage A (sub-structs) goes, serial, with the fence cluster flat: 156 -> 61 top-level fields, about 0 s build change.
- Stage B is limited to Host-free leaves (about 4.5% of host-core); bot or mcp leaving host-core needs its own design.
- forge-helper: move the 29 adapted server files into `packages/v1` under `v1-lift.py` pins, then delete the copy (the
  19 bridge files only point at `packages/v1` and go with it).
- Ratchets land first; the desk lowers ceilings with `check-ratchets.ts --lower`.

## Verification

- NOT RUN: builds, timings, `cargo check` for the dependency moves, `v1-lift.py --check`, forge-helper and web typecheck.


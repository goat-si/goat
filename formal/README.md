# Formal verification

`crates/goat2-state-kernels` holds five small rule sets without IO, clocks or unsafe code. Each is checked three ways.

| Rules | Rust | Model |
|---|---|---|
| When a Pen link is dead, who may take over an uplink | `pen_liveness_preimage.rs` | `PenLivenessPreimage.tla` |
| Which machine is the Hub | `hub_lease.rs` | `HubLease.tla` |
| Which paths stay in a repository, which are managed worktrees | `worktree_path_guard.rs` | `WorktreePathGuard.tla` |
| The Z1 frame header and the decoded size limit | `ws_z1_codec.rs` | `WsZ1Codec.tla` |
| What a reconnecting client gets from the latest events | `replay_ring.rs` | `ReplayRing.tla` |

1. **Kani** proves the Rust code for every input within the stated bounds (`crates/goat2-state-kernels/src/proofs/`).
2. **TLC** checks every state of a small model, for example that two machines never act as the Hub at the same time.
3. **Traces** tie the two together. Fixed runs of the Rust code are recorded in `traces/positive/`. A second implementation in
   TypeScript (`scripts/formal-traces/`) and TLC both replay them. The five traces in `traces/negative/` have one false line
   each, and both must refuse exactly that line.

The production crates do not call the kernels yet. Until they do, a proof here says nothing about a change made only there.
The devlog entry, now only in the repository history, lists the source of each rule and the deliberate differences:
[2026-12-24-state-kernels-formal-verification.md](https://github.com/goat-si/goat/blob/886e6ac55bfb308d9daa9fe62964a26100849167/docs/design/devlog/2026-12-24-state-kernels-formal-verification.md).

## Run it

```sh
cargo test -p goat2-state-kernels
node --test scripts/check-formal-traces.test.ts
node scripts/check-formal-traces.ts formal/traces/positive/*.ndjson
node scripts/check-formal-models.ts <tla2tools.jar>            # TLC 1.7.4, needs Java
cargo kani -p goat2-state-kernels --output-format terse -j > kani.log   # Kani 0.69.0
node scripts/check-kani-results.ts kani.log
```

`.github/workflows/formal-verify.yml` runs all of it and pins the tool versions and checksums.

## Change a rule

1. Change the Rust kernel, its unit test and its proof.
2. Change the same rule in `formal/tla/<Model>.tla` and in `scripts/formal-traces/`, from the rule and not from the Rust code.
3. Write the traces again: `cargo run -p goat2-state-kernels --example emit_traces -- formal/traces/positive`.
4. Copy the change into `traces/negative/`, keeping its one false line, and update `expected.json` when the line moved.

Numbers in a trace stay below 2^31, because TLC integers have 32 bits.

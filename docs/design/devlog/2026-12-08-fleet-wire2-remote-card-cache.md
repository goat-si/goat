# Fleet wire 2 remote card cache

Base: `c8001b1a3aeb3a3d91f62e31970444ba5b2e565c`.

Partial work: `crates/goat2-thread-store/src/remote_card_cache.rs` exposes machine inventory and source-numbered card reads, including empty machines. `crates/goat2-mesh/src/cards.rs` and `remote.rs` can hydrate a detached projection with a fresh hub generation and the persisted source cursor. Hydrated entries count against the machine cap.

The production mirror, writer, lifecycle wiring, name persistence for empty snapshots, startup membership audit, and restart integration remain unimplemented. Production constructs remote links in `crates/goat2-host/src/server.rs`, not `host_open.rs`.

Verification: `scripts/disk-preflight.sh` passed (933 GB free); `cargo fmt --check` passed; `python3 scripts/check-layers.py --manifests` passed; `node scripts/check-discipline.ts` reported zero findings; `cargo test --locked -p goat2-mesh -p goat2-thread-store --lib` passed (173 and 71 tests). The focused new tests first failed to compile because the requested APIs were absent, then passed after implementation.

NOT RUN: requested clippy, host-mesh and host-core tests, new two-host integration test, and independent C4 review. The end-to-end feature is not complete.

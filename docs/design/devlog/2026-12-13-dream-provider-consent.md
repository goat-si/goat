# Memory Dreaming provider consent

- Issue #5804 was observed on nightly `868bcae59b7c62c678e97236722f6f97f0fc9038`. Fix base is `f36d4641766a96716d4a0211c4eeced860a9cb9c`.
- `apps/web/src/settings/memory/MemoryDreamProviderConsent.tsx` exposes per-machine grants in Memory & Storage → Memory → Configure. The switches use the selected machine's provider and settings feeds. With All environments selected, grants apply to the connected machine. A saved grant remains visible if a provider disconnects or is removed.
- `crates/goat2-host-memory/src/memory/dream/model_tier.rs` applies the existing egress allowlist to Agentic Auto and pinned resolution. The status and transaction paths use the same resolver, and the memory service refreshes status after a successful consent update.
- `cargo test -p goat2-host-memory --locked` passed all 284 tests. The new regression verifies a ready provider gets zero calls after revocation. `cargo clippy -p goat2-host-memory --all-targets --locked -- -D warnings` exited 0.
- Linux Chromium verified the Configure switches and deterministic/agentic status transitions with a synthetic Claude provider and host status fixture.
- NOT RUN: packaged macOS or live Claude session. Runtime execution was verified with a fake provider that fails the test if called after revocation.

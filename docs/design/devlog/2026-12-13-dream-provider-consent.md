# Memory Dreaming provider consent

- Issue #5804 was observed on nightly `868bcae59b7c62c678e97236722f6f97f0fc9038`. Fix base is `f36d4641766a96716d4a0211c4eeced860a9cb9c`.
- `apps/web/src/settings/memory/MemoryDreamProviderConsent.tsx` exposes per-machine grants in Memory & Storage → Memory → Configure. The switches use the selected machine's provider and settings feeds. With All environments selected, grants apply to the connected machine. A saved grant remains visible if a provider disconnects or is removed.
- `crates/goat2-host-memory/src/memory/dream/model_tier.rs` applies the existing egress allowlist to Agentic Auto and pinned resolution. The status and transaction paths use the same resolver, and the memory service refreshes status after a successful consent update.
- `cargo test -p goat2-host-memory --locked` passed all 284 tests. The new regression verifies a ready provider gets zero calls after revocation. `cargo clippy -p goat2-host-memory --all-targets --locked -- -D warnings` exited 0.
- Focused web tests cover one settings patch per grant or revocation and the two fallback reasons. The 48-test rerun also passed the translation catalog layout checks after the copy edits finished.
- Review follow-up: ready routed providers can be explicitly authorized without a separate sign-in. A synthetic ready Codex route reproduced the hidden switch and now exercises one grant and one revoke.
- The full web run reported failures across eight suites. Focused reruns passed the catalog and four other previously failing suites. A control checkout without the consent changes reproduced failures in host status, Bot Chat Find, and Thread Find.
- Linux Chromium verified the Configure switches and deterministic/agentic status transitions with a synthetic Claude provider and host status fixture.
- NOT RUN: packaged macOS or live Claude session. Runtime execution was verified with a fake provider that fails the test if called after revocation.

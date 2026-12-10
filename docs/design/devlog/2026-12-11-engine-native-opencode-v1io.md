# OpenCode native: 1.x I/O slice

The server adapter ports `apps/engine-helper/src/engines/opencode/runtime.ts` and was published early at `af5e6984e9` for the session slice. Probe, catalog, text generation and Go usage map the matching files under `apps/engine-helper/src/engines/opencode/`; the pinned API reference is `@opencode-ai/sdk@1.15.13`.

The crate tests include mock external health/auth, inventory/catalog, text generation and deletion, timeout cleanup, variants and usage credential retry. Runtime selection and the session implementation belong to the parallel slices. `cargo test -p goat2-engine-opencode`: 48 passed, 0 failed. `python3 scripts/check-layers.py --manifests`: 50 crates, 0 violations. Clippy exits 101 on scaffold dead-code errors and pre-existing `collapsible_if` errors in common/screen_approval.rs and common/tool_images.rs; V1-IO errors reported by the run are dead-code findings.

Open parity work: the CLI probe has not been exercised against fake binaries; the catalog command-timeout path needs an integration test; the usage reader needs further malformed credential, database and network-failure tests; text failure and cancellation cases need broader parity tests. Timeout cleanup after dropping a generation future is scheduled asynchronously. The shared child-process stderr tail is smaller than the helper's 64 KiB version-probe limit. No live OpenCode test has been run.

NOT RUN: native integration with the other slices, a real OpenCode server, cross-platform tests, and the full helper scenario matrix.

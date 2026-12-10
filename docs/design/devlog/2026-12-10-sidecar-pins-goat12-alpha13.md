# Sidecar pins: cua-driver goat.12 and agent-iphone alpha.13 (2026-12-10)

Lane G2-4 (Wave 3) bumps both bundled sidecars together, on `origin/goat2` `c4a7d510bcb`.

- cua-driver: `cua-driver-rs-v0.73.1-goat.9` -> `cua-driver-rs-v0.73.1-goat.12` (goat-cu `db24d9be468c0eaa6fbcc3c44bb56674a682b422`, goat-ci release run `48547903215`). Brings host-only `type_secret` (goat-cu #378) and the macOS background work in #379, #382, #383, #384 and #385, plus the new opt-in `move_window_to_current_space` tool.
- agent-iphone: `v0.1.0-alpha.12` -> `v0.1.0-alpha.13`. The binary still reports `agent-iphone 0.1.0`, so `SIDECAR_VERSION` is unchanged.

## Pin locations

- `crates/goat2-host-cua/src/cua/pin.rs`: commit, tag, run id, version, five archives and SHA-256s.
- `scripts/fetch-cua-driver.sh`: tag, version, commit, five SHA-256s.
- `Cargo.toml` comment and `cua-driver-contract` rev; `Cargo.lock` contract entry only (version and source lines). `cargo metadata --locked` resolves with no other change.
- `crates/goat2-phone/src/pin.rs` and `crates/goat2-phone/src/sidecar_tests.rs`: tag, five archives, `classes.dex` and their SHA-256s.
- Sample driver versions in `crates/goat2-contracts/tests/cua_install_driver.rs`, the web fake host and two TS tests; release names in `docs/structure/00_map.md`, `docs/structure/40_deps.md`, `docs/parity/computer-use-engine.md`.

## Contract and host compatibility

- `cua-driver-contract` changed in two places between the two commits: `type_secret` joins `ACTION_RESULT_TOOLS`, and `move_window_to_current_space` is classified as an app action. No dependency of the crate changed.
- `cua-driver list-tools` of the goat.12 darwin binary lists 68 tools; `tests/fixtures/cua/pinned-tool-names.json` listed 66. The fixture now matches the binary exactly.
- Observed in goat-cu `cua-driver-core/src/server.rs` (`tools/call` -> `authorize_tool_call`): the MCP server checks the capability manifest before the tool runs, and only then does `tool.rs` check the host key, so a host-only `type_secret` call is refused unless the manifest allows it. GOAT's manifest did not, so host secret fill (`fillSecret` / `fillLogin`) would have been refused on goat.12.
- Fix: `manifest::HOST_ONLY_TOOLS` (`type_secret`) is added to the production manifest and refused by the host on both agent call paths (`call_raw`, `call_envelope`); only `call_host_type_secret` sends it, with the per-start host key. The driver also refuses `type_secret` inside `run_steps`. `move_window_to_current_space` is excluded (GOAT never moves or resizes windows).
- Tests: `host_only_type_secret_is_in_the_manifest_but_refused_on_agent_paths` (new) and the secret-fill fake driver now enforce the manifest the way goat.12 does. Both failed before the host change (manifest lacked `type_secret`; fill refused) and pass after it.

## Verification

- cua-driver goat.12: all five archives pass `shasum -a 256 -c SHA256SUMS`; `gh attestation verify --source-digest db24d9be... --signer-workflow goat-si/goat-cu/.github/workflows/goat-ci.yml` passes for all five and names run `48547903215`; the darwin binary prints `cua-driver 0.73.1-goat.12`; `git ls-remote` shows the tag peels to `db24d9be468c0eaa6fbcc3c44bb56674a682b422`.
- agent-iphone alpha.13: all five archives and `classes.dex` pass `shasum -a 256 -c SHA256SUMS`; the `classes.dex` inside the darwin archive has the same hash; the darwin binary prints `agent-iphone 0.1.0`.
- Every SHA-256 in both pin files and the fetch script is found in its release's `SHA256SUMS`.
- NOT RUN: live goat.12 secret fill into a real app, and live alpha.13 device runs (covered by fake drivers that mirror the wire contract).

## Review

- Round 1 (Codex `gpt-6.1-terra` xhigh, on `6c4ddb9758b`): no P0/P1. It re-checked every SHA-256 against both `SHA256SUMS`, the tag peel, the contract diff and the agent paths (no bypass found). The P3s are fixed forward: two stale present-tense goat.9 comments, the alpha.12 test name, and this entry's source citation for manifest-before-key.

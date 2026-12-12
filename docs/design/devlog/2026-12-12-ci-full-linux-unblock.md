# ci:full Linux unblock: phone hello caps, feed footer port, sandbox passwd home

## Goal

The Linux Rust jobs of `ci:full` run 48977416452 (the first full run with all 61 crates, #5497) go green: the five
tests that failed there pass on `goat2`, with no check weakened.

## Baseline & Audit Evidence

Baseline: `origin/goat2` 7df4a53066987be17f386dc6913fe5c206ba3dd4 (2026-12-12).

- Observed (CI job logs of run 48977416452): `Rust tests (core)` failed
  `goat2-client-core --test projection_contract` ("message footer: meta and actions" step 1, `accepted` true where
  the fixture says false) and `goat2-sandbox --test sandbox_exec` (`sandbox_exec.rs:796`, "must reject user home even
  with HOME unset (stdout=\"ok\")"); `Rust tests (host-it-2-of-3)` failed `goat2-host --test phone_ws` at
  `phone_ws.rs:374` (hello capabilities end with `client_ws.zstd/1` and `dict:09b78446ef28d6cc`, the expected list
  does not).
- Observed (same core job log, rustup step): on the self-hosted Linux runners `$HOME` is a per-slot folder and differs
  from the runner user's passwd home ("$HOME differs from euid-obtained home directory").
- Reported (coordinator, 2026-12-12, same run): `Rust tests (host-crates)` failed
  `goat2-host-cli cli::tests::config_keys_lists_all_31_settings_offline` at `crates/goat2-host-cli/src/cli/tests.rs:2438`
  (53 keys, expected 50).
- Observed (CI job log of `Rust tests (host-it-1-of-3)`, same run, 705 s): `goat2-parity --test provider_matrix` failed
  at `provider_matrix.rs:166`, "6 of 28 cells failed", all six the `claude` cells (GOAT's `initialize` carried
  `"promptSuggestions":true`, the recording did not; each cell then timed out at running).
- Inferred from code at 7df4a53:
  1. `crates/goat2-host-ws/src/ws/phone.rs:1048` appends `CLIENT_WS_ZSTD_CAP` and `CLIENT_WS_ZSTD_DICT_CAP` to every
     phone hello while `WsOptions.client_ws_zstd` is on (`GOAT2_CLIENT_WS_ZSTD`, on unless `0`/`false`/`off`, #5500
     P14-3). The end-to-end phone test's expected list predates it.
  2. #5493 gave user and assistant rows an optional `meta` string and `actions` list (non-empty `id`, string `label`,
     optional string `symbol`) in `apps/mobile/modules/goat-thread-feed/src/reducer.ts` and the shared fixture. The
     Rust port `crates/goat2-client-core/tests/support/feed_reducer.rs` missed the rule. The production
     `goat2_client_core::projection::FeedRow` has no footer fields, so the projector cannot emit one; only the port
     needed it.
  3. `candidate_home_dirs` (`crates/goat2-sandbox/src/unix_paths.rs:341`) protects `$HOME` and the passwd home of
     the real and effective uid. Test cases 2 and 3 removed `HOME` but still wrote to the test's `$HOME`; where that is
     not the passwd home, nothing names the folder a home once `HOME` is gone, so the launcher was right to accept it.
     A test bug: a dev machine stays green only because its `$HOME` equals its passwd home.
  4. The settings registry gained `promptSuggestions` (#5496, agent writable), `memoryDreamAuthorizedProviders`
     (#5494, person only) and `memoryDreamModel` (#5506, person only): 53 keys, 21 agent writable, 32 person only, the
     counts #5523 already pinned in `crates/goat2-host/tests/mcp_control_extended.rs`. The CLI test still said 50/20/30.
  5. Since #5496 the Claude driver adds `promptSuggestions: true` to `initialize` when the session asks for prompt
     suggestions (`crates/goat2-engine-claude/src/engine/inner_process.rs:423`), and the host asks for them from its
     `prompt_suggestions` setting, on by default (`crates/goat2-host-core/src/core/actor/permit.rs:398`). The six
     Claude recordings, written by `crates/goat2-parity/scripts/provider_transcripts.py`, still expected the old shape.

## Decisions

- No production change (this lane, from the findings above): the three failures are stale or wrong expectations.
- `phone_ws.rs` expects the zstd pair behind the same env switch the host reads
  (`goat2_host::ws::client_ws_zstd_from_env`), as it already does for `push/1`.
- `feed_reducer.rs` takes the TS rule as written; a present `symbol` (null included) must be a string, like
  `=== undefined` in the TS.
- `goat2-host-cli` keeps literal counts (53 / 21 / 32) with the key named per addition, like
  `mcp_control_extended.rs`, so a dropped key still fails it. No other hard-coded settings count in the crate.
- The parity recordings are regenerated, not hand-edited: `provider_transcripts.py` now writes
  `"promptSuggestions": true` into Claude's `initialize` (an exact value, the matcher stays exact) and cites the
  driver line, then `providers_json.py` rewrites the pinned sha256. Only the six Claude transcripts and their
  `providers.json` entries changed; every other provider's recording came out byte for byte the same.
- Red proof for the parity cells is the CI job itself (coordinator's call): the local red rerun was stopped after
  about six minutes because each failing cell waits for its timeout.
- `sandbox_exec.rs`: the HOME-unset cases (direct and symlink) target the passwd home read with `getpwuid_r` in the
  test, and a new case 5 rejects the passwd home while `HOME` names another folder, so every machine exercises the CI
  runner's condition.
- No independent review: no production code changed (brief: review only when non-test code in `goat2-sandbox` or
  `goat2-client-core` changes).

## Active Branches/SHAs

| Branch | Owner (lane/thread) | Scope | Tip or landed SHA (date) |
|---|---|---|---|
| `goat2_ci_full_linux_unblock` | ci-unblock thread | the five test fixes (#5529) | PR head (2026-12-12), base 7df4a53 |

## Verification Proofs

On baseline 7df4a53, Linux lane machine (observed):

- `cargo test --locked -p goat2-host --test phone_ws` -> FAILED at `phone_ws.rs:374`, same left/right as CI.
- `cargo test --locked -p goat2-client-core --test projection_contract` -> FAILED, same step as CI.
- `sandbox_exec rejects_home_dir_and_symlink_to_home_in_write_paths_even_without_home_env` -> ok with `HOME` equal to
  the passwd home; FAILED at `sandbox_exec.rs:796` (`stdout="ok"`) with `HOME` set to a scratch folder, as on CI.
- `cargo test --locked -p goat2-host-cli --lib config_keys_lists_all_31_settings_offline` -> FAILED at `tests.rs:2438`
  (53 vs 50).

On this branch (observed):

- `cargo test --locked -p goat2-sandbox --test sandbox_exec` -> 12 passed; the same with `HOME` set to a scratch folder
  -> 12 passed.
- `cargo test --locked -p goat2-client-core --test projection_contract` -> 5 passed.
- `cargo test --locked -p goat2-host --test phone_ws` -> 22 passed.
- `cargo test --locked -p goat2-host-cli --lib` -> 88 passed.
- `cargo build --locked -p goat2-host --bins && cargo test --locked -p goat2-parity --test provider_matrix` -> 2 passed
  (`every_provider_produces_the_scenario_trace`: 0 of the 28 run cells failed; `every_cell_has_a_valid_provider_recording`
  checks the new sha256), 173 s.
- Mutation: with the passwd lookup dropped from `candidate_home_dirs`, the sandbox test fails at case 2 ("must reject
  user home even with HOME unset", `stdout="ok"`); restored, it passes.
- `cargo clippy --locked -p goat2-host -p goat2-client-core -p goat2-sandbox --all-targets -- -D warnings` and
  `cargo clippy --locked -p goat2-host-cli --all-targets -- -D warnings` -> exit 0; `cargo fmt --all --check` -> exit
  0; `node scripts/check-discipline.ts origin/goat2 HEAD` -> 0 findings; `pnpm check:ratchets` -> exit 0.

NOT RUN: `sandbox_exec` on macOS (the test is `cfg(unix)`; the next `ci:full` macOS job covers it).

## Open Gaps

None known. The next `ci:full` on the `goat2` tip after this lands confirms the Linux Rust jobs.

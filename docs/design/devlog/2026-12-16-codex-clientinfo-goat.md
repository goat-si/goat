# Codex clientInfo identifies GOAT, originator stays T3 Code

## Goal
Codex requests from GOAT 2 carry a `(GOAT; <version>)` User-Agent suffix so OpenCodex can tell GOAT
from upstream T3 Code. Codex still receives the `T3 Code` originator, so its model catalog selection
does not change.

## Baseline & Audit Evidence
Baseline `413e24d5c4` (goat2, 2026-12-16).

- Inferred from code: `crates/goat2-engine-codex/src/protocol/client.rs:40-57` used one constant,
  `CODEX_CLIENT_NAME = "T3 Code"`, for `initialize` `clientInfo.name` and `clientInfo.title` and for
  the `CODEX_INTERNAL_ORIGINATOR_OVERRIDE` variable set in `src/engine/factory.rs:441` and
  `src/text_generation.rs:314`.
- Reported by the coordinator (live capture, codex-cli 0.178.0): with that setup every request sends
  `user-agent: T3 Code/0.178.0 (...) (T3 Code; <ver>)`. With the originator left at `T3 Code` and
  `clientInfo` set to `GOAT`, Codex keeps `originator: T3 Code` and appends `(GOAT; <ver>)`, which
  OpenCodex classifies as `goat`.
- Inferred from code: every Codex app-server `initialize` goes through `InitializeParams::goat`
  (`src/engine/start.rs`, `src/engine/fork.rs`, `src/probe.rs`, `src/auth.rs`, `src/hooks.rs`,
  `src/realtime.rs`), so one constructor covers all sessions.
- Inferred from code: `crates/goat2-parity/src/fake_codex.rs` (`param_mismatch`) does not compare
  `initialize` params, so the GOAT 1 parity recordings keep `T3 Code` and still replay.

## Decisions
- Two constants in `src/protocol/client.rs`. `CODEX_ORIGINATOR = "T3 Code"` is the originator
  variable (GOAT 1 `CodexClientIdentity.ts:4`) and `CODEX_CLIENT_NAME = "GOAT"` is the
  `clientInfo` name and title (lead, per the coordinator's brief).
- The engine's own transcript fixtures (`tests/fixtures/codex-0.167.0/*.json`) compare
  `clientInfo.name` and `title` exactly (`src/transcript.rs` wildcards only the version), so their
  expected `initialize` frames now say `GOAT`. Their sha256 rows in `REVIEW.md` are updated with a note.
- `crates/goat2-host-core` is unchanged.

## Active Branches/SHAs
| Branch | Owner (lane/thread) | Scope | Tip or landed SHA (date) |
|---|---|---|---|
| `goat2_codex_clientinfo_goat` | Codex clientInfo lane | goat2-engine-codex only | see the PR (2026-12-16) |

## Verification Proofs
On the branch head, on Linux:
- Red first: with `CODEX_CLIENT_NAME` set back to `"T3 Code"`,
  `cargo test -p goat2-engine-codex --lib initialize_identifies_goat` fails
  (`left: String("T3 Code")`, `right: "GOAT"`). It passes with `"GOAT"`.
- `engine::factory::originator_tests::app_server_keeps_t3_code_originator` checks that the app-server
  launch sets `CODEX_INTERNAL_ORIGINATOR_OVERRIDE=T3 Code`.
- `cargo test -p goat2-engine-codex`, `cargo fmt --all --check`,
  `cargo clippy -p goat2-engine-codex --all-targets -- -D warnings`, `pnpm check:ratchets` and
  `node scripts/check-discipline.ts` all exit 0.

NOT RUN: a live Codex capture from this branch (the coordinator's capture used the same settings).
NOT RUN: macOS and Windows runs. The change has no platform-specific code.

## Open Gaps
None known. The text-generation launch (`src/text_generation.rs`) has no unit test seam for its
environment. It uses the same `CODEX_ORIGINATOR` constant, which the factory test pins.


# 2026-12-12: provider matrix for six canonical parity scenarios (Wave 5 PR-069)

## Scope

Part 2 parity. `crates/goat2-parity` replayed its canonical scenarios only against Codex (and three fx scenarios).
This change replays six of them against five more local providers through a real goat2-host with each provider's own
GOAT 2 driver: Claude, Cursor, Antigravity, Grok and Pi (30 cells). OpenCode follows in its own change: its driver
talks HTTP and SSE to an `opencode serve` process (`crates/goat2-engine-opencode/src/runtime/server.rs`), which needs
a replay server rather than a stdio replay.

Scenarios: `simple_turn`, `followup_queued_in_order`, `interrupt_ack_then_terminal`, `restart_active_run_settles`,
`queue_cancel_while_active`, `queue_edit_then_start`. The steer scenarios are left out on purpose: a provider that
cannot steer takes a steer as a queued input, so the host-level trace differs by provider capability
(`steer_missed_becomes_followup` on Antigravity records `input.accepted` mode `queue`, not `steer`).

## Design

- `providers.json` per scenario maps provider -> stream; `LoadedScenario::load_for_provider` swaps the scenario's
  only stream for it (threads rebound, v1 target unsupported) and runs the same validation as `load`. Runner flag
  `--provider`.
- ACP: `AcpFlavor` gains Antigravity, Grok and Cursor; `goat2-parity-fake-acp` accepts each flavor's launch
  arguments (`GOAT2_PARITY_ACP_FLAVOR`) and answers Cursor's `--version`/`status`/`--list-models` probes.
- Claude: `src/fake_claude.rs` replays stream-json lines (`$request:<subtype>` answers GOAT's control requests,
  `result` held for the runner's release) and `goat2-parity-fake-claude` answers `--version`, `auth status` and
  the control probe.
- Pi: the same replay in its Pi dialect (`pi.rpc`: command types, `agent_settled` ends a turn, `abort` stops one);
  `goat2-parity-fake-pi` answers `--version` and the discovery process; the runner writes the `pi` provider
  instance with the replay CLI as its `binaryPath`.
- `process_may_stop` recording record: the Claude driver closes the CLI once it has the interrupt answer
  (`engine/session.rs:426`), so whether the turn's `result` is written is timing. The interrupt request comes before
  the point and stays required. `compare` accepts the expected frames after the point as optional
  (`LoadedScenario::outbound_may_skip`).
- Two cells are known gaps (`NOT_COVERED`, no recording listed): the interrupt on Antigravity and Grok. Both restart the agent right after an interrupt, and whether `session/cancel` goes out first depends on
  whether the prompt already settled (a settled prompt gets none, `crates/goat2-engine-acp/tests/grok.rs:566`). The
  runner saw the cancel missing in 3 to 4 runs of 10 with the host trace still right, so a recording that requires the
  cancel flakes and one that makes it optional would pass a driver that never sends it. No other test proves the send
  either: `crates/goat2-engine-acp/tests/antigravity.rs:2422` checks the restart and `grok.rs:776` the settled outcome.
  Open for the ACP lane: an assertion at the driver's write boundary that the cancel goes out, and why the Antigravity
  prompt counts as settled in those runs although the replay holds its answer.
- Recordings are written by `scripts/provider_transcripts.py` from each driver's observed frames (the fake's
  `frames-<claim>.jsonl`) and the driver code cited in each transcript's `authored.follows`;
  `scripts/providers_json.py` rewrites `providers.json` with their hashes.

## Proofs

- RED (`f4930c072b2`, matrix test with the runner and loader support, no recordings): `cargo test -p goat2-parity
  --test provider_matrix`: 0 passed, 2 failed; `36 of 36 cells failed` (the matrix then had OpenCode and the steer
  scenario), every `providers.json` missing.
- GREEN: `cargo test -p goat2-parity --test provider_matrix`: both tests pass, 28 cells run, 2 known gaps.
  Every provider subset was run again and stays green.
- Review round 1 (Codex gpt-6.1-terra, high) found 2 P1s, both fixed. (1) The Antigravity/Grok interrupt recordings
  made `session/cancel` optional, so a driver that never sent it would pass; those recordings are gone. Round 2
  pointed out that the driver tests first cited for them do not assert the send either, so the cells are now listed
  as known gaps (above), not as covered. (2) The Claude recordings matched any `control_request`; initialize, mcp_set_servers and
  interrupt now match their own subtype and shape. P2 left for later: the ACP `initialize` and `session/new`
  params are still wildcarded. GOAT 1 has recorded interrupt transcripts for several providers
  (`apps/server/src/orchestration-v2/testkit/fixtures/index.ts`); lifting them where the protocol versions match is
  a follow-up.
- Pre-existing failure fixed on the way: `tests/goat2_runner.rs` `fx_prompt_error_fails_run_passes_on_goat2` failed on
  `origin/goat2` (checked with this crate's `origin/goat2` sources): #5199 made `format_prompt_rpc_error`
  (`crates/goat2-engine-acp/src/engine/shared_prompt.rs`) record the agent's error as `Internal error: fx parity: model
  backend unavailable`, and the scenario still expected the raw JSON `data`. Its expected `cause` now matches.

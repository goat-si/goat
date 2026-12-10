# goat2-parity: ACP engine variant and fx replay scenarios (2026-12-10)

Lane: Part 2 P2-D parity, step 1 of the ACP plan in
[2026-12-09-acp-flavor-tool-search.md](./2026-12-09-acp-flavor-tool-search.md) ("Parity plan for ACP providers").
Base: `origin/goat2` `97814a7b8c`. Branch: `goat2_acp_parity_fx`. Scope: `crates/goat2-parity/` only.

## Audit on the base

- Observed: `crates/goat2-parity/src/scenario.rs` `Engine` had only `Codex`; the GOAT 2 runner always started threads
  on instance `codex` (`goat2_runner.rs` `command_for_step`), so no ACP provider had a parity scenario.
- Read from code: the host takes the fx program from `GOAT2_FX_BIN` (`goat2-host-service` `config.rs`), probes it with
  `--version`, `status --json`, `models --json` (`goat2-engine-acp` `probe_fx.rs`) and launches `fx acp`; an agent
  without HTTP MCP gets GOAT's stdio bridge from `GOAT2_ACP_MCP_BRIDGE` (`mcp.rs` `mcp_servers_for`). So an ACP
  replay can stand in for fx with no host change.
- Grok is left for a later slice: its probe opens an ACP `initialize` of its own (`probe_grok.rs`) and its launch
  pins isolated auth slots.

## Change

- `Engine::Acp { flavor: AcpFlavor::Fx }` (JSON `{"acp": {"flavor": "fx"}}`); the runner starts threads on the
  engine's instance.
- `src/fake_acp.rs` + bin `goat2-parity-fake-acp`: strict ordered replay after GOAT 1's `acp-replay-agent.ts`
  (`<any>` matching, per-method FIFO response pairing, one session per agent process via claim files, reports in the
  fake codex's format), answers fx probes, holds the `session/prompt` response on the runner's release budget,
  logs GOAT's frames with bearer tokens redacted. Recording checks `textContains`/`textExcludes` (codex recordings
  refuse them).
- `provenance.authored` for hand-written ACP sessions (names itself, cites what it follows, v1 never supported).
- Scenarios `fx_simple_turn` (thread on fx; prompt carries the bridge hint and no `search_tool` sentence; two
  streamed chunks become one answer), `fx_interrupt_ack_then_terminal` (`session/cancel`, run interrupted),
  `fx_prompt_error_fails_run` (JSON-RPC error, run failed with the agent's error, no request opened). v1 targets
  pending (no v1 ACP driver here; v1 also sends the Grok sentence to every ACP agent).

## Verification

- Red first (observed): with `crates/goat2-parity/src`, `Cargo.toml` and the schema at the base and the new tests
  and scenarios in place, the four fx runner tests failed (the runner refused the unknown `acp` engine) and 6 of 7
  new loader tests failed; `tests/scenarios.rs` did not compile (`authored` missing).
- Green (observed): `cargo test -p goat2-parity --locked` all pass, including the 10 `tests/goat2_runner.rs` process
  tests (the 2-4 failures the 2026-12-09 entry saw do not reproduce on this base).
- `an_fx_prompt_breaking_the_text_check_fails_on_goat2` proves the prompt check bites.
- Review round 1 (Codex gpt-6.1-terra xhigh, on `396174b614`): P1 a held turn end counted as consumed when
  queued, so a never-sent `session/prompt` response could still pass; P2 the ACP binary was required for Codex
  runs; P2 error `runtime_exit` records were ignored. Fixed in the next commit: emitted frames count only once
  written, a frame still queued at shutdown is a named mismatch, the turn end that answers `session/cancel` goes
  out at once (with strict counting the interrupt scenario failed: the host stopped the agent before the runner's
  release), the ACP binary is checked only for an ACP stream, and an error exit is refused at load (v1
  `acp-replay-agent.ts:233`). New tests cover each.
- Review round 2 (same reviewer, on `43f464932d`): PASS, no P0/P1. P2 fix forward: the cancel flag is per
  process; key it by session or prompt once a recording overlaps sessions (one session per process today).
- Observed on `43f464932d`: `cargo test -p goat2-parity --locked` all pass (11/11 runner process tests; the
  interrupt scenario consumed whole in 5/5 repeat runs), `cargo clippy -p goat2-parity --tests -- -D warnings`
  clean, `cargo check --workspace --all-targets --locked` ok, `cargo fmt --all --check` ok, `pnpm check:ratchets` ok,
  `python3 scripts/v1-lift.py --check` 0 problems, `check-discipline.ts` 0 findings.
- NOT RUN: Windows build and runner tests (no Windows host in this lane; the change adds no `cfg`-gated code);
  full CI (`scripts/ci-full.sh`, owner batch).

## Next

Grok (probe session, auth slots), Antigravity and registry agents; the six P2-D scenarios per provider (approval,
question, resume, subagent); a v1 runner driving `provider-acp` with the same transcripts; recorded sessions to
replace the written ones.

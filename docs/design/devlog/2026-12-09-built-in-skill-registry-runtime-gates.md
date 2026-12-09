# Built-in skill registry and runtime skill gates (Core C-1 + Part 6A-1)

## Goal

Every built-in skill (computer-use, browser, screen-code, goat-discipline, goat-docs, code-mode,
phone-use, artifacts) can be turned off and on through one registry, and turning one off really
takes the capability away at runtime: code-mode refuses `code.run`, browser refuses tab calls,
phone-use refuses phone calls and computer-use refuses app calls, each without touching the other
surfaces. The live capability mask treats the headless browser helper as a browser.

## Baseline & Audit Evidence

Baseline `origin/goat2` `6c49e20b8fe3` (2026-12-09). Inferred from reading code on that commit:

- `skill.set_enabled` (`crates/goat2-host-core/src/mcp/control_extended.rs`) and
  `validate_skill_set_enabled` (`crates/goat2-host-ports/src/mcp/control_extended.rs`) only knew the
  five `BuiltInSkillName` variants, so code-mode, phone-use and artifacts were rejected with an
  explicit `built_in` scope, and without a scope they were written into `disabled_global_skills`
  (also reported by the coordinator cross-check on the same base).
- `skill.list` listed the same five only; `is_registered_built_in_skill_name` missed artifacts.
- `permit.rs` passed `code_mode_listed` to the session instructions without the disabled list, so
  the `<code_mode>` block stayed on with code-mode off (also reported by the coordinator).
- `is_code_mode_disabled_live` (`crates/goat2-host-core/src/core/mcp_ops.rs`) checked only the
  provider Code Mode setting.
- The screen cell dispatcher (`crates/goat2-host-screen/src/screen/child/cell_loop.rs`) had no
  skill check: with browser off, `screen.openTab()` still opened tabs.
- `compute_live_capability_mask` (`crates/goat2-host-core/src/core/actor.rs`) derived
  `browser_capable` from the desktop relay only, while session start (`permit.rs`) used
  `tab_port.tabs_ready()` (desktop relay or headless helper), so the two disagreed on headless hosts.

Pre-build audit: Terra (gpt-6.1-terra, high, review) PASS, no P0/P1; notes taken: keep app/phone
availability consistent with their gates, `device.*` stays separate from phone screen calls, test
toggles between cells and surface independence. GOAT 1 parity was not checked by the auditor
(reference checkout unreachable).

## Decisions

- One registry, `BUILT_IN_SKILL_REGISTRY` in `crates/goat2-host-skills/src/skills/builtin.rs`,
  feeds validation, scope inference, canonical names and `skill.list`.
- Code-mode off: no code-mode skill or `<code_mode>` block at session start, and `code.run` refused
  live through `is_code_mode_disabled_live`. `tools/list` stays frozen for prompt-cache stability,
  as it already does for the provider Code Mode setting.
- Screen surfaces: the screen supervisor takes a host-installed surface policy (same pattern as
  the vault policy), read per call, so a toggle applies to the next call of any cell, including
  `code.run` cells. A refused call answers `skill_disabled` with `nothingSent: true` and a next step.
- Scope reaches past the brief's file list where the real gate lives: the validator in
  `goat2-host-ports`, `is_code_mode_disabled_live` in `core/mcp_ops.rs`, the refusal message in
  `goat2-host-mcp` `code_run.rs`, and the per-call hook in `goat2-host-screen` (supervisor, child,
  cell loop). No forbidden path (`scripts/`, `goat2-phone`, `goat2-cua`, `device/`, `prelude.js`,
  `packages/`, `apps/`) is touched.
- C-Gate round 1 (Terra xhigh) on `3f300ac7bb`: FAIL, one P1. With phone-use off, a `code.run`
  cell could still read an opened phone through `device.screenshot` (`goat.call` is dispatched
  before the screen surface check). Round 2 gates the agent device paths in
  `crates/goat2-host-core/src/mcp/device_dispatch.rs` (outside the forbidden `src/device/`):
  `device.list`, `device.open`, `device.screenshot` and the `authorize_device_open` pre-check answer
  `skill_disabled` while phone-use is off, including the re-checks during `device.open` (the session
  is released); `device.close` stays available. Its P2 on screen-code was taken too: `screen.run`
  refuses with `skill_disabled` while screen-code is off.

## Active Branches/SHAs

| Branch | Owner (lane/thread) | Scope | Tip or landed SHA (date) |
|---|---|---|---|
| `goat2_c1_6a1_skill_ssot_browser_gate` | C-1 / 6A-1 lane | this entry | code `21a3569006` + round 2 on base `6c49e20b8fe3` (2026-12-09) |
| `goat2_track-c1-builtin-skills-seam-b` | Track C-1 (Part 2, Seam B) | enum SSOT + goat_run listing | base `96ca4710a1` (2026-12-09) |

## Verification Proofs

Red first, observed on base plus the new tests only (2026-12-09):

- `disabled_browser_skill_refuses_tab_calls_and_leaves_other_surfaces_alone`: with browser off,
  `screen.openTab()` still opened a tab (`code` was null, `opened: true`).
- `live_capability_mask_counts_the_headless_helper_as_a_browser`: `browser_capable` false on a
  helper-only host.
- `disabled_code_mode_skill_turns_code_run_off_live`: `is_code_mode_disabled_live` false with
  code-mode off.
- `a_disabled_code_mode_skill_keeps_code_mode_out_of_the_session_prompt`: `<code_mode>` in the
  prompt with code-mode off.
- `every_registered_built_in_skill_validates_in_built_in_scope`: "Unknown built-in skill
  'code-mode'".
- `skill_list_and_set_enabled_persist_and_are_idempotent` (goat2-host): code-mode without a scope
  answered `scope: global` and landed in `disabledGlobalSkills`.
- `every_built_in_skill_is_registered_once_in_the_registry`: did not compile before the registry
  existed (`is_registered_built_in_skill_name("artifacts")` was false on base).

Green on `21a3569006` (Linux, `RUST_TEST_THREADS=4`): `cargo test` for goat2-host-skills 55,
goat2-host-ports 124, goat2-host-screen 307, goat2-host-mcp 182, goat2-host-service 483,
goat2-host-core 1465, all 0 failed; goat2-host 1631 passed, 1 failed:
`forge_wiring::wave_b3_multi_pr_thread_pull_request_and_git_status_over_ws` (`crates/goat2-host/tests/forge_wiring.rs:4792`), which
fails identically on base `6c49e20b8fe3` with this change stashed, so it is pre-existing and
unrelated. `cargo clippy` on those seven crates `--all-targets -- -D warnings` clean,
`cargo fmt --all --check` clean, `pnpm check:ratchets` pass.

Round 2 (device and screen-code gates). Red first on the round-1 head plus the new tests:
`disabled_phone_use_skill_refuses_agent_device_paths_and_reenables` (`device.list` answered
`device_access_disabled`, so it was never gated by phone-use) and
`disabled_screen_code_skill_refuses_screen_run` (the cell ran and returned 7);
`phone_use_off_refuses_device_paths_releases_a_mid_open_session_and_keeps_close` needed the new
backend hook to compile. Green after: goat2-host-core 1467 passed, 0 failed; goat2-host 1631
passed, 1 failed (the same pre-existing forge_wiring test); clippy on the seven crates and
`cargo fmt --check` clean.

NOT RUN: macOS and Windows builds/tests (Linux machine only); `cargo clippy --workspace` (ran the
seven affected crates plus their reverse dependent goat2-host); GOAT 1 parity read (v1 checkout on
the home Mac unreachable from the auditor).

## Open Gaps

- A process that is already running when code-mode is turned off keeps `goat_run` in
  `tools/list` (frozen for prompt-cache stability); its calls are refused with
  `code_mode_disabled`. A process that starts with code-mode off no longer lists it (Track C-1
  follow-up below).
- The forge_wiring failure above belongs to the forge lane.

## Track C-1 follow-up: one enum, goat_run listing (base `96ca4710a1`)

Audit on `96ca4710a1`: the registry, `skill.set_enabled`, the prompt gate in `permit.rs` and the
live `code.run` refusal from the entry above were in place, and Seam B
(`builtin-skill-core-wiring`) was already 0. Two gaps remained:

- `goat2_contracts::BuiltInSkillName` (and the generated TypeScript union) still had five
  variants, `phone-use` was listed through a second table (`EXTRA_NAMED_BUILT_IN_SKILLS`), and
  `parse_built_in_skill` was a separate hand list.
- `Host::resolve_code_mode_exposed` (`crates/goat2-host-core/src/core/mcp_ops.rs`) froze the
  `goat_run` exposure from the provider Code Mode setting only, so a process started with
  code-mode off still listed `goat_run` in `tools/list`.

Decisions: `BuiltInSkillName` gains `CodeMode`, `PhoneUse` and `Artifacts`; each
`BUILT_IN_SKILL_REGISTRY` entry carries its variant (a test pins slug == serde name ==
`built_in_skill_str`), `parse_built_in_skill` reads the registry, and phone-use's listing row moves
into `NAMED_BUILT_IN_SKILL_META` (same `skill.list` order). `is_named_built_in_skill` and the
new `named_built_in_skill_body` arms are unchanged in behavior (phone-use still loads through
`named_built_in_skill_body_by_name`). `effective_code_mode` / `code_mode_off` in
`goat2-host-skills` turn the code-mode skill into `ProviderCodeMode::Off`; exposure resolves with
that setting (frozen false for the process, like provider Off) and the live check keeps its
provider-instance read. `packages/goat2-client` `SPECS` gets the three entries. The web Settings
list and composer `MESSAGE_INVOCABLE_BUILTIN_SKILLS` are unchanged subsets. A-Gate (codex
xai/grok-4.7 xhigh): PASS, no P0/P1; its P2s were taken.

Red first: `disabled_code_mode_skill_keeps_goat_run_out_of_a_new_process_listing`
(`crates/goat2-host-core/src/screen/browser_helper_host_tests.rs`) failed on base at the
code-mode-off assertion (`goat_run` exposed), green after.

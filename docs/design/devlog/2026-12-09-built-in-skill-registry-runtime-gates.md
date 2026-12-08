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

## Active Branches/SHAs

| Branch | Owner (lane/thread) | Scope | Tip or landed SHA (date) |
|---|---|---|---|
| `goat2_c1_6a1_skill_ssot_browser_gate` | C-1 / 6A-1 lane | this entry | pending |

## Verification Proofs

Pending.

## Open Gaps

Pending.

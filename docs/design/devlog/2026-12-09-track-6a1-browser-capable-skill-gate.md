# Part 6A-1 follow-up: browser_capable and agent browser access, surface reasons, screen.run token guide

## Goal

Finish Track 6A-1 on latest `origin/goat2`: the live capability mask, the screen availability contract and
the `screen.run` guide tell the truth about the browser surface.

## Baseline & Audit Evidence

Baseline `origin/goat2` `e02c13d8e7` (2026-12-09). Read on that commit:

- Already landed, nothing to do: the built-in skill registry and runtime gates (#4616, devlog
  `2026-12-09-built-in-skill-registry-runtime-gates.md`), including `disabled_built_in_skills("browser")`
  refusing tab calls per call (`disabled_screen_surfaces` in
  `crates/goat2-host-core/src/core/mcp_ops/screen_run.rs`) and the headless helper counted as a browser in
  the live mask; the agent browser policy and the `browser_not_installed` tab refusal (#4625).
- Gap: `compute_live_capability_mask` (`crates/goat2-host-core/src/core/actor.rs`) ignored
  `enable_agent_browser_access`, while turn start (`browser_skill_available` in `permit.rs`) and the tab
  gate honour it. The 6A-4 devlog names this as the gap left to 6A-1.
- Gap: `screen.run` tab availability said `available: true` while agent browser access was off.
- Gap: `FallbackTabPort::availability_json` emits `reason: "browser_not_installed"`, which
  `ScreenSurfaceUnavailableReason` (`crates/goat2-contracts/src/screen.rs`) did not list, so it decoded as
  `Unknown`.
- Gap: the `screen.run` guide in `crates/goat2-host-mcp-catalog/src/registry.json` told agents to use a
  runtime-supplied `invocationToken`, but `screen_run_owned` refuses every token
  (`screen_invocation_token_unvalidated`).

## Decisions

- The live mask calls `permit::browser_skill_available`: one policy for turn start, live mask and tab gate.
- Tab availability with agent access off answers `available: false`, `code: browser_disabled`, the same code
  as the tab refusal.
- `BrowserNotInstalled => "browser_not_installed"` added to the open enum; `packages/contracts-rs`
  regenerated. `packages/v1/contracts/src/screenCode.ts` stays a verbatim v1 lift.
- The guide now says to omit `invocationToken`. The input schema still lists the field (contract unchanged).
- `host-core-src-lines` net 0: the app availability match in `screen_run.rs` uses a short alias.

## Active Branches/SHAs

| Branch | Owner (lane/thread) | Scope | Tip or landed SHA (date) |
|---|---|---|---|
| `goat2_track-6a1-browser-capable-skill-gate` | Track 6A-1 | this entry | code `58462c803f` on base `e02c13d8e7` (2026-12-09) |

## Verification Proofs

Red first on base plus the new tests (2026-12-09, Linux):

- `agent_browser_access_off_clears_the_live_mask_and_tab_availability` (goat2-host-core): "the live mask
  must agree with turn start and the tab gate".
- `fallback_availability_json_covers_all_states` (goat2-host-screen): `browser_not_installed` parsed as
  `Unknown`.
- `screen_run_guide_matches_a_host_that_refuses_every_invocation_token` (goat2-host-mcp-catalog): the guide
  contained "runtime-supplied".

Green on the branch head: recorded below once the runs finish.

## Open Gaps

- `packages/v1/contracts/src/screenCode.ts` keeps the v1 literal list without `browser_not_installed`
  (verbatim lift; GOAT 2 hosts do not decode screen results with it).

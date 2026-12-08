# Unwired stub placeholders: audit of the 48 and the web cleanup

## Goal
Lower the `unwired-stub-placeholders` ratchet (`scripts/ratchets.json`) as far as is safe from a TS-only
machine. Remove stale "not available yet" wording on web surfaces that have shipped, and leave honest
refusals for deferred features alone.

## Baseline & Audit Evidence
Baseline `origin/goat2` `025fedd378` (2026-12-08). Observed: `node scripts/check-ratchets.ts` reports
`unwired-stub-placeholders 48 / 48`. The ratchet (`scripts/lib/ratchet-source.ts` `PLACEHOLDER`) counts
"not available yet" / "coming soon" in string literals of production `apps/` and `crates/` files, plus
JSX `snapshot={null}`. All 48 matches are "not available yet"; there is no "coming soon" and no
`snapshot={null}`.

Inferred from code: goat2-host ships the projects module (`crates/goat2-host-core/src/core/commands.rs`
`watch_projects` returns the store or its open error, and `execute_10_16.rs` `project_frame` refuses with that
reason). The host words the refusals "Projects are unavailable." (`goat2-host-projects/.../clone_tracker.rs`),
"Projects are unavailable: {err}" (`goat2-host-core/src/projects/scripts.rs`) and "Project cloning is
unavailable." (`goat2-host-ports/src/api.rs`, `goat2-host-ws/src/ws/mod.rs`). The web's "not available yet"
copies predate the module.

| # | Location (at `025fedd378`) | Text | Verdict |
|---|---|---|---|
| 1 | apps/web/src/host/demoWorld.ts:266 | fake refusal reason "this feed is not available yet" | stale: now a real store reason, "projects.json is already open in another GOAT host" (service.rs error shape) |
| 2-3 | apps/web/src/host/fake-host/commands-forge.ts:17,19 | "Project cloning is not available yet." | stale: matches host "Project cloning is unavailable." |
| 4 | apps/web/src/host/fake-host/state.ts:342 | "Projects are not available yet." | stale: matches host "Projects are unavailable." |
| 5 | apps/web/src/v1/seam/goat2/addProject.ts:40 | toast "Projects are not available yet: {reason}" | stale wording on a live refusal path: now "Projects are unavailable: {reason}" |
| 6 | apps/web/src/v1/seam/state/projects.ts:176 | same, for palette add project | same as 5 |
| 7 | apps/mobile/src/features/agent-awareness/remoteRegistration.ts:944 | push token not yet issued (log) | honest timing; outside this lane (mobile lanes) |
| 8 | apps/mobile/src/features/threads/ThreadWorkflowGroup.tsx:174 | child thread not created yet (a11y hint) | honest timing; outside this lane (mobile lanes) |
| 9 | crates/goat2-host-checkpoint/src/checkpoint/mod.rs:2095 | "The {} scope is not available yet." | honest deferred refusal; Rust |
| 10-13 | crates/goat2-host-core/src/core/commands/execute_11_13.rs:96,125,231,257 | freshSession / webhook schedules | honest deferred refusals; Rust |
| 14 | crates/goat2-host-core/src/core/mcp_ops.rs:289 | cross-thread attachments | honest deferred refusal; Rust |
| 15 | crates/goat2-host-core/src/core/mcp_ops/attachments_requests.rs:490 | remote host.diagnostics | honest deferred refusal; Rust |
| 16 | crates/goat2-host-core/src/core/mcp_ops/decisions_tasks.rs:305 | remote task.cancel | honest deferred refusal; Rust |
| 17-20 | crates/goat2-host-core/src/core/mcp_ops/schedules.rs:218,225,350,361 | freshSession / webhook schedules | honest deferred refusals; Rust |
| 21-22 | crates/goat2-host-core/src/core/mcp_ops/thread_actions.rs:102,138 | checkpoint fork / merge-back | honest deferred refusals; Rust |
| 23 | crates/goat2-host-core/src/core/mcp_ops/thread_read_wait.rs:394 | stopCascade | honest deferred refusal; Rust |
| 24 | crates/goat2-host-core/src/core/mcp_ops/thread_search.rs:27 | remote thread.search | honest deferred refusal; Rust |
| 25 | crates/goat2-host-core/src/mcp/remote_dispatch/peer_launch.rs:65 | reportDelivery 'inbox' | honest deferred refusal; Rust |
| 26 | crates/goat2-host-core/src/mcp/remote_dispatch/remote_control.rs:368 | stopCascade (remote) | honest deferred refusal; Rust |
| 27 | crates/goat2-host-cua/src/cua/live_control.rs:289 | window bounds not known yet | honest timing; Rust |
| 28-35 | crates/goat2-host-mcp/src/mcp/call_pipeline.rs:944,952,974,986,1267,1299,1353,1433 | freshSession, webhook, checkpoint fork, merge-back, stopCascade, cross-thread attachments | honest deferred refusals; Rust |
| 36 | crates/goat2-host-ports/src/api.rs:190 | `HostApi::watch_projects` default | trait default for hosts without projects; wording could become "this host serves no projects" in a Rust lane |
| 37 | crates/goat2-host-ports/src/mcp/remote_dispatch.rs:89 | reportDelivery 'inbox' | honest deferred refusal; Rust |
| 38-45 | crates/goat2-host-ws/src/ws/mod.rs:1603,1610,1615,1641,1927,1937,1958,2021 | feed refused when the host lacks it | wording candidate for a Rust lane (host-without-feed, not "yet"); Rust |
| 46 | crates/goat2-host-ws/src/ws/peer/panel.rs:338 | same feed refusal (peer) | same as 38-45 |
| 47 | crates/goat2-host-ws/src/ws/remote_panel/stream.rs:973 | matches the checkpoint "commit scope" refusal text | must change together with #9; Rust |
| 48 | crates/goat2-parity/src/mesh30/server.rs:38 | `FEED_NOT_AVAILABLE` parity constant | mirrors the ws refusal; Rust |

## Decisions
- Fix #1-#6 by using the real host's wording and keep every refusal path (each one is still reachable
  when the projects store fails to open). Update the `sidebar.header.projectsUnavailable` tooltip in all
  9 locales to the same wording, and update the matching unit, browser and e2e expectations.
- Leave #7-#8 untouched (mobile file boundary) and #9-#48 untouched (Rust; this machine must not build
  Rust). Each is either an honest refusal of a deferred feature or a timing message. Rewording #36, #38-#48
  is possible later in a Rust lane, with tests.
- Ceiling 48 -> 42.

## Active Branches/SHAs
| Branch | Owner (lane/thread) | Scope | Tip or landed SHA (date) |
|---|---|---|---|
| goat2_hygiene_unwired_stubs | hygiene lane (macbookair) | web placeholder wording + ratchet 48 -> 42 | see PR (2026-12-08) |

## Verification Proofs
On the branch tip (base `025fedd378`): web typecheck; `pnpm check:i18n` -> 9 languages, 0 problems;
`python3 scripts/v1-lift.py --check` -> 0 problems; vitest unit (addProject, projectScriptRun,
ProjectsSettingsPage, PullsSidebar, ThreadSidebarHeader) -> 5 files, 49 tests passed;
`node scripts/check-ratchets.ts` -> unwired-stub-placeholders 42 / 42; `node scripts/check-discipline.ts origin/goat2 HEAD` -> 0 findings.

NOT RUN: any Rust build or test (TS-only machine); Playwright e2e (`settings-projects.spec.ts`, `boards.spec.ts` edits are text-only).

## Open Gaps
1. Rust wording lane: #36 and #38-#48 say "not available yet" about hosts that lack a feed; reword them
   to "this host does not serve this feed" with ws tests, on a Rust machine.
2. Deferred features (#9-#35, #37) leave the count only when the feature ships.


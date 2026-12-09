# 2026-12-09 unwired-stub-placeholders audit

Lane: `goat2_hygiene_unwired_stub_placeholders`, base `f218e68581` (origin/goat2).
Ratchet: `unwired-stub-placeholders` (`scripts/lib/ratchet-source.ts` `PLACEHOLDER`:
`(not|isn't|aren't) available yet|coming soon` in production code, plus JSX `snapshot={null}`). Ceiling 41, measured 41.
Excluded paths (owned by open PRs): `apps/web/src/host/**`, `apps/web/src/v1/**`, `apps/web/src/threads/ThreadMode*`,
`apps/web/src/sidebar/cardShell*`, `apps/web/src/entities/**`, `apps/web/src/decisions/**`.

## Outcome

All 41 findings were read in context. None is a dead stub, a leftover `snapshot={null}` or obsolete placeholder text:
each is a reachable runtime refusal of an option that has not shipped, a refusal for a feed a host does not serve, a
wire-compatibility string, a real runtime wait state, or a data-limit note; one sits in a path an open PR owns. The
refusals need a product feature (wiring the option) or a product decision (dropping it from the catalog); the wire and
fallback strings must stay; the 3 wait-state false positives need a reviewed detector allowlist with fixtures, which is
a ratchet change outside this lane. Eliminated: 0. Ceiling stays at 41.

## Rejected approach

The first plan moved the duplicated refusal sentences into shared constants in `goat2-host-ports` (one per option)
and lowered the ceiling 41 -> 18. The independent plan audit (Codex gpt-6.1-terra xhigh) raised a P1: the same 7 options
and 9 ws feed paths would still refuse, so the drop would come only from call sites no longer containing the text, which
is detector gaming under the owner's rule. Agreed and reverted. Single-sourcing remains a reasonable maintenance change
only together with a detector that counts the constant's uses, so the ceiling would not move; that is follow-up work, not
part of this lane.

## Audit table

| # | Finding | Kind | Why it stays / what removing it needs |
|---|---|---|---|
| 12 | Schedule refusals: webhook schedules and `freshSession` (`goat2-host-mcp` mcp/call_pipeline.rs:976,984,1006,1018; `goat2-host-core` core/mcp_ops/schedules.rs:218,225,350,361; core/commands/execute_11_13.rs:96,125,231,257) | Unshipped option, refused at the pre-approval router check, the host effect and the command path | Product feature: GOAT 1 documents webhook and freshSession in its schedule contract (`packages/v1/contracts/src/agentSurface/entries/schedule.ts` lines 11-13, 98-100); GOAT 2 refuses them honestly. Each layer is live (router refuses before approval; effect guards other entry paths). |
| 4 | Checkpoint fork / merge-back (call_pipeline.rs:1299,1331; core/mcp_ops/thread_actions.rs:102,138) | Unshipped option | Product feature (fork or merge back from a checkpoint source point). |
| 3 | `stopCascade` (call_pipeline.rs:1385; core/mcp_ops/thread_read_wait.rs:405; mcp/remote_dispatch/remote_control.rs:374) | Unshipped option, local and remote | Product feature. |
| 2 | Attachments to another thread (call_pipeline.rs:1465; core/mcp_ops.rs:289) | Unshipped option | Product feature. |
| 2 | `reportDelivery: "inbox"` (`goat2-host-ports` mcp/remote_dispatch.rs:89; `goat2-host-core` mcp/remote_dispatch/peer_launch.rs:65) | Unshipped option, sender and receiver prechecks | Product feature. |
| 11 | "this feed is not available yet" (`goat2-host-ws` ws/mod.rs:1646,1653,1658,1684,1979,1989,2010,2073; ws/peer/panel.rs:338; `goat2-host-ports` api.rs:190; `goat2-parity` mesh30/server.rs:38) | Refusal for a `watch_*` feed a WsHost does not provide | Reachable through the `WsHost` trait defaults (fake/test hosts, the parity mesh-30 host). The TS host double (`packages/v1/client-runtime/src/goat2/testing/hostDouble.ts`) mirrors the text. Wording change alone would be gaming. |
| 1 | `goat2-host-checkpoint` checkpoint/mod.rs:2113 "The {} scope is not available yet." | Fallback for diff scopes `diff_list` does not serve | Commit diffs are served by `serve_commit_diff`; older remote hosts emit this exact text. |
| 1 | `goat2-host-ws` ws/remote_panel/stream.rs:973 "The commit scope is not available yet." | Wire compatibility | Matches older remote hosts' message to tell the user to update that host. Must not change. |
| 1 | `goat2-host-cua` cua/live_control.rs:289 window bounds | Runtime wait state | The window has no bounds yet; detector false positive. |
| 1 | `apps/mobile` agent-awareness/remoteRegistration.ts:944 | Debug log of an async wait for the push token event | Detector false positive. |
| 1 | `apps/mobile` threads/ThreadWorkflowGroup.tsx:174 accessibility hint | Runtime state (child thread not created yet) | Detector false positive. |
| 1 | `apps/mobile` usage/UsageRouteSections.tsx:254 per-model daily note | Data limit: only a period total exists for that model | Wiring needs per-model daily totals from the host usage model (and the mobile simulator gate). |
| 1 | `apps/web/src/host/remoteAction.ts`:2 | Not categorised | Excluded path owned by an open PR; not inspected for removal here. |

Total: 12 + 4 + 3 + 2 + 2 + 11 + 1 + 1 + 1 + 1 + 1 + 1 + 1 = 41.

## Follow-ups for the owner

- Decide per unshipped MCP option (webhook schedules, freshSession, checkpoint fork/merge-back, stopCascade,
  cross-thread attachments, inbox report delivery): wire it, or drop it from the catalog schema. Either removes its
  2-4 findings.
- Detector false positives (3 runtime wait states): an explicit, reviewed allowlist with fixtures in
  `scripts/lib/unwired-seams.test.ts` would correct the count honestly.
- Optional maintenance: single-source the refusal texts once the detector counts constant references.

## Verification

Observed now on the lane branch (docs-only diff on base `f218e68581`):

- `pnpm check:ratchets`: exit 0, `unwired-stub-placeholders 41 / 41`, no ratchet failing.
- `python3 scripts/v1-lift.py --check`: 0 problems.
- `node scripts/check-discipline.ts origin/goat2 HEAD`: 0 findings.
- Plan audit and final review: Codex gpt-6.1-terra xhigh review tasks (plan audit P1 accepted, see above).

NOT RUN: typecheck, vitest, cargo check and cargo tests (no code change ships; the reverted constants draft was
not compiled to completion).

## Follow-up lane: planned registry and wait-state allowlist (ceiling 41 -> 38)

Base `3676f7f336` (origin/goat2). Scope: `apps/web/src/planned/registry.ts` and the findings above.

- Wait states: the 3 runtime wait-state false positives above (`goat2-host-cua` live_control.rs window bounds, the
  mobile Live Activity push-token debug log, the mobile workflow-row hint) are exempt through
  `PLACEHOLDER_WAIT_STATES` in `scripts/lib/ratchet-source.ts`. Each entry exempts one finding, in its own file, on
  the line holding its exact sentence; a second copy or another refusal in the file still counts, and
  `stalePlaceholderWaitStateFindings` (asserted by `scripts/lib/ratchets.test.ts`) fails when an entry's file or
  sentence is gone. No mobile source changed. Unshipped-option refusals stay counted, as decided above.
- `apps/web/src/host/remoteAction.ts`: current hosts forward remote thread actions (`feeds_status.rs`
  `remote_thread_commands` and `remote_side_chat_fork` are always true), so "isn't available yet · Local threads
  only for now" was false; the refusal now says the action needs a newer GOAT 2 on this machine. Project settings of a
  remote thread is still not forwarded (Settings > Projects is device-only) and keeps an honest "isn't available yet",
  so this file still counts 1.
- Planned registry: `pull-requests` and `panel-pull-requests` removed. Forge runs on every packaged host; the rail
  never showed Pulls without forge (v1 `destinationRail.logic.ts`: shown = available && wanted), so the planned rail
  branch was dead, while the rail More menu listed Pulls as disabled "Planned". It now opens the Pulls screen, which
  already says "Forge integration is not enabled on this host."; a kept right-panel Pull Requests tab shows the same
  reason. Translation keys removed in all 9 locales.

Red first: `829f3bd635` (ratchet wait-state test failing on the CUA line counting) and `0c04d74567` (web tests: rail
Pulls opens without forge, right-panel forge reason, remote-action wording; 8 failing).

C-Gate round 1 (Grok 4.7 xhigh): REQUEST CHANGES, all folded. P1: the newer-host sentence also showed before any host
status (flags `null`); `remoteActionDetail` now takes the flag and says the action waits for this machine's GOAT 2 to
report what it forwards while it is `null`, and only `false` or absent names an older host (shortcuts, sidebar rows and
menu, fork palette; a disconnected client keeps its not-connected reason). P2: an exemption covers only the match
whose span lies inside one occurrence of the sentence in the text the detector reads (masked Rust, or the one TS
string), so a comment or an earlier stub on the line never borrows it; the stale check uses the same test. P3: the
right panel's unavailable reasons end in an exhaustive check.

C-Gate round 2 (final): one P1, folded: the command-palette thread menu (`useThreadActionMenu.ts`) still collapsed the
flags to `false`; it now passes them as the host said them, and while away from the host every operate item says
"Not connected to GOAT host." instead of a reason chosen from flags it can no longer vouch for. Red test committed
before the fix (it failed on the wait sentence; the disconnected assertion runs after it).

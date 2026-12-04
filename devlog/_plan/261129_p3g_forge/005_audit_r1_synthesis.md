# 005 — A1 findings change the authorization and persistence design

Independent review task `p3g-roadmap-audit-r1` returned FAIL. All eleven findings are accepted and
recorded in its GOAT review ledger. The root cause was naming boundaries without following some of
their consumers and crash paths. Rev-4 makes the following concrete repairs before re-audit.

| Finding | Root cause and accepted repair |
|---|---|
| F1 caller policy | The plan treated dock approval as the whole write policy. WP4 now applies v1's `prWriteGate` to every MCP write: active-run fence, non-plan/writable credential, and external `source-control:write` live reauthorization, all server-derived and tested with zero provider calls. |
| F2 approval continuation | “Later command” had no owner. UI `ResolveRequest` success now invokes the exact action through HostClient; approved state offers an explicit Continue after restart. MCP approval queues a deterministic wake that asks the origin thread to reissue the exact write with the decision id. |
| F3 guide generation | Guide update was mislabeled as settings. WP4 now owns v1's head-bound generate/join/run pipeline, real project/remote validation, checkout/diff/activity/stack input, a structured coding-provider run, normalization and persistence. Owner/E approved a contract-marked `ThreadKind::ReviewGuide` using normal admission, read-only/never-approve and View log/Cancel/usage from the PR. |
| F4 watch recovery | Watermark and queued wake could separate. `input.accepted` gains optional PR-wake metadata; one log append atomically queues the wake and advances watch progress. Fold removes stale queued wakes on unwatch/close/merge/new head, and admission rechecks generation/head before engine delivery. |
| F5 automatic watches | Automatic was only a stored label. WP4 creates it on created/agent links when project policy allows, subject to archive/settlement/subagent/Stop guards. Automatic watches may run headlessly but do not hold Working like explicit watches. |
| F6 PR Code | File contents lacked paths/patches. Add `pr.diff`, `pr.diffPaths`, file revisions/content, cursor/commit/revision semantics and multi-file tests. P3-G supplies data; P3-D owns rendering/workers. The raw patch cap is exactly 10,000,000 bytes. |
| F7 decision authority | A separate SQLite ledger violated thread-log ownership. Pending/approved/declined facts ride additive fields on `request.opened`/`request.resolved`; consumed/dispatched/completed/unknown use `pull_request.action` events. Fold/checkpoint/card reconstruct everything; no forge-actions.sqlite exists. |
| F8 real detail | WP2 implements real `pr.detail`; WP3 registers its contract on an explicit fake backend only and normal production Inner.forge is not_available. WP4 installs the real producer before enabling production detail/MCP reads. Real watch commands stay unregistered until WP4. |
| F9 structure | The owner update is `aee4689e509827175233e3a08c2a216bc1f05b4e` on origin/goat2, verified with `git show`; it is not yet in the lane's checked-out base. Rev-4 states this precisely and integration/rebase must include it before merge. |
| F10 units | 004/040 use the diff PRD's 10,000,000 bytes, with exact-boundary tests. |
| F11 phase maps | WP2 owns only the credential store/resolver, not the future ForgeConnect frame; WP3 adds that frame and WsHost/McpHost effects. WP3 creates `host/gitActions.ts`'s prerequisite through WP2's real host git interface; WP4 adds the file. |

## New cross-lane decisions with evidence

- Owner approved the internal guide worker and PR-domain guide store, but selected product scratch
  `<dataDir>/scratch/forge/guide`, not lane-tool `~/.cache`. The PR shows View log, Cancel and
  usage; any engine request fails closed rather than waiting for a hidden person.
- Owner confirmed v1-shaped `HostSettings.projectSettingsOverrides[projectId]` with
  `reviewGuide {enabled, model, instructions}` and `pullRequestWatchPolicy`. P3-C acknowledged
  additive/open-enum/closed-frame/schema-parity conventions. Lane E
  `mcp:8940ee3e-09a7-4da7-9ce1-9d103e794ff0` accepted the host conditions and reviews the host
  integration. P5-P supplies canonical Project/workspace and later verified repository identity;
  generation refuses missing identity with the owner-provided visible text.
- The older lane-E address/worktree was retired/missing. The current address was obtained from lane
  G and the exact confirmed text was delivered successfully.

The same architect must reflect on the changed decision persistence, watch queue and guide-run
decisions. The same independent reviewer then checks every A1 finding against rev-4. No production
edit occurs during this repair.

## Rev-4.1 architect reflection repair

Four further design details are folded into rev-4.2:

1. `input.accepted` also carries optional action-continuation metadata and the action fold keeps
   `continuationAccepted` after queue delivery/removal, compaction and restart. The existing agent
   answer input is reused, never doubled. An approved-but-unconsumed action remains visible for an
   explicit Continue even after its one wake was delivered.
2. Thread callers and outside clients are separate branches. Thread writes need a live run;
   outside-client writes use their client session, project/repository access, source-control:write
   and live reauthorization without inventing a thread/run. An authorized outside write is tested.
3. Guide generation checks a new driver-enforced read-only/never-approve execution capability.
   Codex must map it to actual read-only sandbox + never-approve transport before becoming eligible;
   every other driver refuses until it proves equivalent enforcement. Host request rejection remains
   a backstop, not the primary control.
4. cxc work-phase dependencies are immutable after registration. Instead of editing that graph or
   silently activating WP3 after an absent producer, WP3's public reads are explicitly fake-backend
   test wiring and production `Inner.forge` stays unavailable. WP4 depends on WP2+WP3 and enables
   the real production path. This is the A1 reviewer-allowed alternative to a WP3 real producer.

Rev-4.2's remaining external-action gap is folded into rev-4.3: an outside merge/close/action must
supply `targetThreadId` naming an existing PR-linked thread it is authorized to access. The dock
and action log live there. No origin agent is invented. The client reissues the same idempotent action
with decisionId after approval/restart to continue or observe pending/completed/unknown results; the
person may also use the PR's Continue control. Missing/unauthorized/unlinked target threads refuse
before request.opened or provider dispatch. External approval/restart/result tests are mandatory.

Rev-4.3's reservation gap is folded into rev-4.4. Generic MCP dedupe cannot compare the whole args
object or replay the initial needs_you result. An action-specific reservation strips only decisionId
for its canonical comparison, binds the original operation/target/arguments and permits only that
durable decision's continuation. Live caller authorization/reauthorization runs before reservation
lookup, pending observation, execution or completed-result replay. The fold's consumed/dispatched/
completed state arbitrates concurrent UI Continue and outside retry.

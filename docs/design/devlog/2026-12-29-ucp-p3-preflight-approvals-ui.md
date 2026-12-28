# UCP P3: fleet preflight and the Agent approvals page

## Goal

Before a control plan reaches any machine, GOAT can say which machines can take it, what stops the others and in which
order the ready ones go. In Settings, a person sees what agents may do without asking again, stops it with one click,
and reads what each machine answered.

## Baseline & Audit Evidence

Baseline `8d6554eaa5` (2026-12-29).

- Observed: `crates/goat2-host-mcp-dispatch` has no `src/control/mod.rs`. Its `control` module is declared inline in
  `src/lib.rs:74`, so `pub mod preflight;` is there.
- Observed: the baseline has no contract, command or HTTP route for scoped task leases, approval receipts, lease revoke
  or undo. The coordinating thread confirmed it (reported, 2026-12-29): PR-5 (`feat/ucp-p1-human-approval-lease`) adds
  `ActionApproval`, `ScopedTaskLease` and `revoke_lease`, and PR-4 (`feat/ucp-p1-control-registry-plan`) adds
  `control.{find,plan,run,status,undo}`. Neither was on `origin` when this work started.
- Observed: the web client already reads two real sources. The decision inbox has the requests that wait for the person.
  `GET /api/connectors/snapshot` has the actions of connected apps that are always allowed, and
  `POST /api/connectors/standing-grants/revoke` revokes one.

## Decisions

1. **The evaluator cannot send anything.** `evaluate` in `src/control/preflight.rs` is a pure function over snapshots,
   without a `Host` or a link. `known_fleet` builds the snapshots from state the host already holds (fleet rows and
   each peer's last status answer). The only machines to contact are `FleetPreflightReport::targets`.
2. **What is not known counts as not able.** An online machine without a recent status is `missing_capability` with the
   hint `wait_for_status`. A status the fleet marks `cached` on an online machine is not used, because its run count may
   have changed. Unreported health is not good health, so such a machine is never the canary.
3. **One reason per machine, in a fixed order:** offline, outdated, missing capability, busy. An offline machine lists no
   other gap, because its last status proves nothing about now.
4. **Active runs hold back only actions that would interrupt them** (`needs_idle`). Runs that wait on a person count.
   Queued work does not, because it has not started.
5. **The canary is a healthy peer before this machine.** This machine coordinates the rollout, so a bad change should
   not reach it first. R2, R3 and R4 plans need a canary. Without a healthy ready machine the plan is blocked
   (`no_healthy_canary`).
6. **Cordon and drain do not block a control plan.** They are about placing new threads, and an idle drained machine is a
   good place for a restart or an update.
7. **No invented rows in the page.** `AgentApprovalsMain` passes only what the host answers today. Leases and receipts
   are typed props with PR-5's field names. Without them the page shows nothing for them and does not claim that there
   are none.
8. **The agent's own words stay outside the signed facts.** They sit in a dashed box with an explicit label, as plain
   text in a `bdi` element, so direction marks cannot reorder the words around them.
9. **Undo only for an accepted, reversible action.** An unknown outcome asks the person to check that machine first.
10. **Another machine's permissions are read-only here,** as they already are in the Connectors Hub.

## Hooks for PR-4 and PR-5

| Hook here | Plugs into |
|---|---|
| `preflight::known_fleet` and `preflight::evaluate` | `control.plan` (PR-4) before it offers a plan. `control.run` contacts `targets()` only, wave by wave |
| `RequiredAction { path, capability, needs_idle }` | the action registry (PR-4) |
| `PlanRisk` | the `riskClass` type of PR-5. The local enum goes away when that type lands |
| `AgentApprovalsSection.activeLeases`, `onRevokeLease` | the `ScopedTaskLease` list and `revoke_lease` (PR-5) |
| `AgentApprovalsSection.receipts`, `onUndoReceipt` | the receipts of `control.status` and `control.undo` (PR-4) |

Until PR-4 lands, `preflight` has no production caller, and until PR-5 lands the lease and receipt rows have no
production data.

## Verification Proofs

See the pull request for the commands on its final head.

- Built demo bundle in GOAT's browser: the page listed two always-allowed actions, Revoke posted `{"grantId":"g1"}` and
  the row left, Open Inbox opened the inbox.
- Rendered in light, dark and Korean, at 860 px and 390 px: no text below 12 px, no horizontal overflow.
- Known on Windows, not caused by this change: `src/i18n/catalogGroups.test.ts` fails because it compares
  `i18n\\coreCatalog.ts` with a forward-slash prefix. All 95 reported entries are that file.

## Open Gaps

1. PR-4 and PR-5 wiring (table above).
2. An approval given with "Always allow this session" ends with its session and is not listed here.

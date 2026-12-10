# macOS Computer Use helper switch UX and Phone Use independence

## Goal
On macOS, clicking Allow (or Open System Settings) for Computer Use makes the GOAT 2 Computer Use helper
raise macOS's own prompt, so its switch appears in System Settings without dragging a nested `.app`. When a
grant stays off, Settings names the cause in one line (no switch yet, stale entry, another helper copy,
standalone `goat2-host`, helper not answering) with copyable `tccutil reset` commands for the active helper
bundle id. Phone Use works and explains itself without Computer Use. Both get a setup checklist dialog.

## Baseline & Audit Evidence
Baseline `c7c64a0787a` (origin/goat2, 2026-12-10).

- Reported (owner, via coordinator): on another Mac the nested helper had no switch in System Settings; Phone
  Use users were told about Computer Use.
- Inferred from code at the baseline: the helper already implements `permissions(prompt:)`
  (`apps/desktop/native/computer-use-helper/main.swift:458`), but only the engine's in-call grant wait used
  `prompt: true` (`crates/goat2-host-cua/src/cua/engine/launch.rs:425`); Settings only opened System Settings.
  The helper refuses launches from an untrusted parent, so the host (its trusted parent) must spawn it.
- Inferred: Phone Use on the host was already independent of `computerUseEnabled` and the desktop app engine
  (phone methods route before the app engine, `crates/goat2-host-screen/src/screen/child/cell_loop.rs:401`;
  the phone-use skill depends on `screen_capable`, `crates/goat2-host-core/src/core/actor.rs:216`). The brief's
  anchors (`child.rs:2276`) were stale. The only coupling: the person's host-wide emergency stop, whose phone
  refusals said "Computer use emergency stop" (`crates/goat2-host-ports/src/phone_policy.rs:51`,
  `crates/goat2-host-screen/src/screen/phone_remote.rs:402`).
- Reported (coordinator audit): Thread Dock / Inbox permission cards opened the guide without a target
  (`apps/web/src/v1/seam/goat2/dock/DockQueueChrome.tsx:88` at the baseline), pointing at the main app.

## Decisions
- Host route `POST /lifecycle/cua/permissions/request` (UI bearer token, desktop-only caller) instead of a new
  ClientFrame: the prompt can only appear on this Mac's screen, so remote scope never offers it.
- Keep the emergency stop shared across screens and phones (person safety); only its phone wording changes.
  The wire code `computer_use_emergency_stopped` is unchanged.
- The macOS checklist lives in its own dialog; `ComputerUsePlatformReadinessCard.tsx` (Lane CUA-Linux) untouched.
- Input Monitoring is an optional row (it never blocks completion); its grant is not reported to the web, so the
  row shows Optional with Open Settings and never claims a check.

## Active Branches/SHAs
| Branch | Owner (lane/thread) | Scope | Tip or landed SHA (date) |
|---|---|---|---|
| `goat2_cua-mac-helper-ux-phone-decouple` | Lane CUA-Mac-Phone | host route, desktop bridge, checklists, entry-point parity | `2e78c1b836a` + this entry (2026-12-10) |

## Verification Proofs
On `3261bce5392` unless noted (review fixes in `2e78c1b836a`):
- Independent review (Codex gpt-6.1-terra xhigh, read-only, exact `3261bce5392`): APPROVE, no P0/P1. Two P2s fixed in
  `2e78c1b836a`: the dialog focus trap re-ran on each permissions poll (red-first test failed on the old shell), and a
  stale Allow outcome outlived live reads (client tests). Web settings vitest 592 pass, typecheck exit 0, ratchets exit 0.
- Red first: `cargo test -p goat2-host-ports --lib host_phone_access_policy_enforces` failed at
  `phone_policy_tests.rs:486` with the old copy, passes after. Dock test "ask the helper first" failed on the
  baseline `DockQueueChrome.tsx` (`['guide:accessibility']`, no prompt), passes after.
- `cargo test -p goat2-host-cua --lib permission_request` -> 3 passed (helper receives `prompt: true`).
- `cargo test -p goat2-host-core --lib -- lifecycle_cua_routes phone_use_works_with_computer_use_off` -> 3 passed.
- `cargo fmt --all -- --check`, `cargo clippy --workspace --all-targets --locked -- -D warnings` -> clean.
- `pnpm -r --filter @goat2/web --filter @goat2/client --filter @goat2/desktop typecheck` -> exit 0.
- Desktop `node --test 'src/**/*.test.ts'` -> 1408 pass, 0 fail; web vitest settings + dock + inbox -> 682 pass;
  client `setupChecklist.test.ts` -> 12 pass.
- `pnpm check:ratchets`, `pnpm check:i18n` (0 problems), `scripts/v1-lift.py --check` (0 problems),
  `scripts/check-discipline.ts` (0 findings).

NOT RUN: a real macOS TCC prompt from a signed Nightly helper (needs the packaged app on a Mac with the helper
unregistered); cross-platform full CI (`scripts/ci-full.sh`, coordinator batches it); remote-Mac scope in a live mesh.

## Open Gaps
1. Prove the real switch appears: on a Mac with the Nightly helper unregistered, click Allow and capture System
   Settings (owner or coordinator, packaged app).
2. Input Monitoring status could be reported in `ComputerUsePermissions` so the optional row can show a check.


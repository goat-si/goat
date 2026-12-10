# Phone waitAuth in the dock, inbox and needs-you count

## Goal
When an agent's phone stops on its own Face ID, Touch ID or passcode prompt (`phone.waitAuth` or the physical iOS proxy's `wait-auth`), the person sees it wherever they are: the thread's composer dock, the Inbox and the needs-you badge count, with Resume, Take over and Stop. Before this change the wait showed only inside the right-side Device panel (`apps/web/src/v1/components/device/DevicePanel.tsx`), so with the panel closed it could not be seen at all.

## Baseline & Audit Evidence
Baseline: `origin/goat2` at `199bc56269b` (2026-12-10). Inferred from reading the code at that commit:

- Two producers. The engine path `crates/goat2-host-screen/src/screen/phone_engine_wait_auth.rs` opens an adapter challenge and polls until it sees the phone go from locked to unlocked; the host learned nothing about it. The device proxy path `crates/goat2-host-device/src/physical_ios/stream_proxy.rs` (`"wait-auth"`) sets `DeviceSummary.wait_auth` through `set_physical_ios_wait_auth` (`device/service_physical_ios.rs`), and only the Device panel reads that.
- The request pipeline already handled `RequestKind::Handoff` from end to end: the store fold, the inbox feed (`crates/goat2-host-ws/src/ws/feeds_inbox.rs`), the needs-you card state, the dock (`apps/web/src/v1/seam/goat2/dock/requests.ts`, `useRequestDock.tsx` -> `HandoffCard`), the Inbox (`InboxRequestCards.tsx` -> `HandoffCard`) and `handoff_take_over` (`core/commands/computer_use.rs`, which already released devices for an unknown `phone`/`device` target).
- The store refuses to append a handoff with an unknown target kind, so a phone target needed a known contract variant.

## Decisions
- Reuse `RequestKind::Handoff` and add a known target, `HandoffTargetKnown::Phone { deviceId }` (`crates/goat2-contracts/src/handoff_request.rs`). This is additive: older builds read it as an unknown target and show it generically. This is the smallest model, and Web, Inbox and mobile already list and count handoffs.
- One source of truth: a host task (`crates/goat2-host-core/src/core/phone_wait_auth.rs`) merges both producers and keeps one thread-level request (`runId` null, origin `engine`) per (thread, phone). It opens the request when the wait starts and closes it `withdrawn` when the wait ends, whatever ended it. The Device panel and the dock read the same wait, so answering in either place clears both.
- The engine publishes its open handoffs on a watch board (`phone_wait_auths.rs`, `PhoneEngine::wait_auths`). An RAII slot removes each entry on every way out: proven unlock, timeout, cancelled cell, refused resume. The resume token is never published.
- A wait from the device service counts only for a thread holding a session on that phone, the same rule the Device panel uses: the proxy's `threadId` is the caller's word.
- Answers act like the Device panel's buttons. Resume (`accept`) acts before the request closes: it calls `resume_device` on a physical iPhone waiting through the device service, and if that fails the command fails and the request stays. It is refused while the engine still holds the wait, because the engine handoff ends only when GOAT sees the unlock, so the dock and Inbox entry stays until then. Stop (`cancel`) cancels the thread's screen cell after the request closes and closes its session on that phone. Take over is `handoff_take_over`, which now releases the thread's phones for a known phone target.
- The person's answer stands for the rest of that wait (no reopen); a new wait opens a new request; wait identity is the engine's challenge id, or the device service wait's host-only `DeviceWaitAuth.generation` (fresh per proxy `waitAuth`, never serialized), so the end of one challenge and the start of the next arriving in one update still open a new request. At start, the host withdraws phone requests an earlier process left open.
- Web: `toDockHandoff` maps a phone target to path `handoff.phone`, and `HandoffCard` shows a phone icon, "Phone unlock", and Resume / Take over / Stop. Seven new `handoff.*` keys are in all 9 locales.

## Active Branches/SHAs
| Branch | Owner (lane/thread) | Scope | Tip or landed SHA (date) |
|---|---|---|---|
| `goat2_phone-waitauth-dock-inbox` | Lane Phone-WaitAuth | contracts + host-screen + host-core + web | see the lane report (2026-12-10) |

## Verification Proofs
On the branch tip (2026-12-10):

- `cargo test -p goat2-host-screen --lib -- wait_auth`: 12 passed, including the new `an_open_handoff_is_published_until_it_ends` and the extended `a_cancelled_call_withdraws_its_handoff`.
- `cargo test -p goat2-host-core --lib -- core::phone_wait_auth core::mcp_ops::handoff_tests`: all passed, including 9 phone wait tests: open and withdraw with inbox and needs-you, Resume and Stop with no ghost or reopen, Resume refused while the engine waits, a new challenge in the same run, take over, restart sweep, the end-to-end host task, the value-free request, and the session guard.
- RED: the two review-driven tests failed with the pre-fix behavior (identity by run id, Resume settling first): `a_new_challenge_in_the_same_run_is_a_new_request` and `resume_is_refused_while_the_engine_still_waits_and_the_request_stays` both FAILED, then passed after the fix.
- `cargo test -p goat2-contracts `OK, including `generated` (bindings regenerated with `GOAT2_CONTRACTS_BLESS=1`).
- Web vitest: the new `phoneWaitHandoff.test.tsx` (fails on the baseline: "expected ... to contain 'Phone unlock'"), `useRequestDock.test.tsx`, `src/host/handoff.test.ts` and `mcpCards.test.tsx`.
- `cargo fmt --all -- --check`; `cargo clippy -p goat2-contracts -p goat2-host-screen -p goat2-host-core --all-targets --locked -- -D warnings`; `pnpm check:i18n`; `python3 scripts/v1-lift.py --check`; `pnpm check:ratchets`; `pnpm -r typecheck` (with `NODE_OPTIONS=--max-old-space-size=6144`: on this 15 GB machine the default heap runs out in apps/web; not checked on the baseline); `node scripts/check-discipline.ts`.
- Review round 2 found two P1s. (a) Service wait identity was constant across consecutive waits after a broadcast lag: fixed with `DeviceWaitAuth.generation` and the test `a_new_device_service_wait_after_a_lag_is_a_new_request`. (b) Physical Resume settles the request while the proxy's backend wait may still run: kept by decision. `DeviceService::resume_device` clears `DeviceSummary.wait_auth` itself (`update_physical_ios_policy(udid, Some(false), None)` in `device/service_physical_ios.rs`), exactly what the Device panel's Resume does, so both views follow the one source of truth; the backend wait outliving that record predates this change and is listed under Open Gaps. Review rounds are capped at two, so this is fix-forward.
- Independent review (Codex gpt-6.1-terra, xhigh, round 1) found two P1s: Resume settled before acting, and wait identity followed the run id. Both are fixed with tests. Two P2s: the initial device snapshot (fixed: the task subscribes, then reads the state) and the proxy's caller-supplied `threadId` (mitigated: a session on that phone is required; binding it to the authenticated proxy identity is fix-forward).

NOT RUN: `cargo clippy --workspace`, because `scripts/disk-preflight.sh` refused (about 32 GB free, under the 40 GB floor), so clippy was scoped to the three touched crates. Also not run: a live physical iPhone Face ID pass, and mobile simulator evidence (`apps/mobile` is unchanged).

## Open Gaps
1. Mobile shows the phone request through its existing generic handoff rendering. A phone-specific mobile card would need a simulator-verified mobile PR.
2. Resume is refused while the engine holds the wait, because only the observed unlock ends it (an agent can never resume its own handoff). A host-side "check now" would let Resume finish immediately when the phone is already unlocked.
3. After Resume on a physical iPhone, the proxy's backend `wait-auth` call can keep waiting after the device service has cleared its `waitAuth` record (Device panel behavior before this change too). Making the proxy end its backend wait on resume would close it in both views.
4. Bind the proxy's `wait-auth` thread to the authenticated proxy identity (review P2). Today a session on that phone is required.


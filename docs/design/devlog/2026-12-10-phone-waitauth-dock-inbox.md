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
- Answers act like the Device panel's buttons. Resume (`accept`) calls `resume_device` on a physical iPhone that waits through the device service; the engine's own handoff needs no resume, because it ends once it sees the unlock. Stop (`cancel`) cancels the thread's screen cell and closes its session on that phone. Take over is `handoff_take_over`, which now releases the thread's phones for a known phone target.
- The person's answer stands for the rest of that wait (no reopen); a new wait (a new run) opens a new request. At start, the host withdraws phone requests an earlier process left open.
- Web: `toDockHandoff` maps a phone target to path `handoff.phone`, and `HandoffCard` shows a phone icon, "Phone unlock", and Resume / Take over / Stop. Seven new `handoff.*` keys are in all 9 locales.

## Active Branches/SHAs
| Branch | Owner (lane/thread) | Scope | Tip or landed SHA (date) |
|---|---|---|---|
| `goat2_phone-waitauth-dock-inbox` | Lane Phone-WaitAuth | contracts + host-screen + host-core + web | see the lane report (2026-12-10) |

## Verification Proofs
On the branch tip (2026-12-10):

- `cargo test -p goat2-host-screen --lib -- wait_auth`: 12 passed, including the new `an_open_handoff_is_published_until_it_ends` and the extended `a_cancelled_call_withdraws_its_handoff`.
- `cargo test -p goat2-host-core --lib -- core::phone_wait_auth`: 7 passed (open and withdraw with inbox and needs-you, Resume/Stop with no ghost or reopen, take over, restart sweep, end-to-end host task, value-free request, session guard).
- `cargo test -p goat2-contracts`, including the `generated` test (bindings regenerated with `GOAT2_CONTRACTS_BLESS=1`).
- Web vitest: `useRequestDock.test.tsx` (new phone dock test; fails on the baseline with "expected ... to contain 'Phone unlock'"), `src/host/handoff.test.ts` and `mcpCards.test.tsx`.
- `cargo fmt --all -- --check`; `cargo clippy -p goat2-contracts -p goat2-host-screen -p goat2-host-core --all-targets --locked -- -D warnings`; `pnpm check:i18n`; `python3 scripts/v1-lift.py --check`; `pnpm check:ratchets`; `pnpm -r typecheck`; `node scripts/check-discipline.ts`.

NOT RUN: `cargo clippy --workspace`, because `scripts/disk-preflight.sh` refused (about 32 GB free, under the 40 GB floor), so clippy was scoped to the three touched crates. Also not run: a live physical iPhone Face ID pass and mobile simulator evidence (`apps/mobile` is unchanged).

## Open Gaps
1. Mobile shows the phone request through its existing generic handoff rendering. A phone-specific mobile card would need a simulator-verified mobile PR.
2. Resume on the engine path only closes the request; the cell still waits for the observed unlock, by design (an agent can never resume its own handoff).


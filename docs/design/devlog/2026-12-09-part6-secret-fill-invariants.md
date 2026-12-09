# Part 6 security: secret handoff and fill invariants

## Goal
A person's one-use secret ref is spent exactly once, only on the site or device kind it was saved
for, and never leaks its value; a fill refused before anything was typed leaves the ref usable.

## Baseline & Audit Evidence
Baseline `origin/goat2` 7cc3109adb (2026-12-09).

- Inferred from reading code, confirmed by two read-only Grok 4.7 xhigh audits (2026-12-09): the
  vault (`crates/goat2-host-secrets/src/requests.rs`, `store.rs`), the ledger
  (`crates/goat2-host-core/src/core/secret_ledger.rs`), `handoff.create` / `handoff.withdraw`
  (`crates/goat2-host-core/src/core/mcp_ops/handoffs.rs`, `access.rs`) and every value-carrying
  `Debug` already fail closed on scope, thread, origin, expiry, replay and withdraw. No leak of a
  value into logs, errors, receipts or `goat.jsonl` was found.
- Observed (red test on 7cc3109adb): a plain `tab.fillSecret` removed the ref before the desktop
  answered, so a desktop refusal with nothing typed (`user_in_control`, `origin_mismatch` on a
  navigated frame, helper-only backend) burned it, although `fillLogin`, `fillCard` and
  `fillOneTimeCode` already restored theirs. GOAT 1 `consumeForOrigin` (`SecretRequests.ts:415-432`)
  also spent the ref first.
- Observed (red test, reported by the fill auditor): host `phone.fillSecret` removed the ref in
  `HostSecretRefProvider::resolve` (`crates/goat2-host-screen/src/screen/phone_engine.rs`), then
  the engine re-checked its fences and the driver could refuse with nothing sent; the ref was gone.
  The switch `host_secret_fill` is off by default, so this is not reachable in shipped builds.
- `crates/goat2-host-cua` (out of this lane's scope) uses no host secret refs; the fill auditor
  found no leak in its secure-field observe and capture redaction.

## Decisions
- Plain browser and device fills use the same reservation as login and card fills
  (`use_secret`, `use_device_secret` over `use_reserved`): a fill that delivered nothing restores
  the ref; any delivery, uncertainty, failure or drop spends it.
- While a fill holds a ref, `read_ref` refuses every other use (`RefUnavailable`), so a reserved
  plain ref can never be handed out twice.
- C-Gate round 1 (Grok 4.7 xhigh, P1): the desktop can refuse a fill after the value is already in
  the control (`AutomationDomHelpers.ts` `fillSecretField` sets the value, fires `input`/`change`,
  and a throwing listener reads back as `field_mismatch`; `unavailable`, `devtools_open` and a
  closed page can also follow the call). Fixed on the host without touching desktop code: only
  refusals that always come before the page is touched (`REFUSED_BEFORE_TYPING` in
  `crates/goat2-host-screen/src/screen/tabs/secret_fill.rs`) put a ref back; every other refusal
  spends it. This also tightens `fillLogin`, `fillCard` and `fillOneTimeCode`, which restored on
  any refusal before this change.
- C-Gate round 1 P2/P3 folded in: `PhoneDriver::fill_secret` documents that `Err`/`NotSent` mean
  nothing was committed; `save_to_file` refuses a ref a fill is holding; the crate doc names
  `use_device_secret`.
- C-Gate round 2 (P1, present on `origin/goat2` before this branch): `fillLoginFields` and
  `fillCardFields` answer `delivery: "none"` when a page listener throws after a field was set, and
  the host restored the login or card on that answer. The host now settles a desktop `"none"` for
  login and card as uncertain (spent) and keeps `"none"` in the receipt. Trade-off: a login or card
  ref is also spent when no field matched. Round 2 P2: `save_to_file` treats an unreadable or
  undecodable row as held. Round 2 confirmed the `REFUSED_BEFORE_TYPING` list: no listed code is
  produced after a setter.
- Desktop follow-up (outside this lane): `AutomationDomHelpers.ts` should read `exceptionDetails`
  after `Runtime.callFunctionOn` and report `unavailable`, so its answers say what happened.
- `consume_for_origin_if` had no caller left and was a non-reserving path to the same values: removed.
- Cell-visible codes for device fills are unchanged (`secret_scope_mismatch`, `credential_unavailable`,
  `invalid_argument`).

## Active Branches/SHAs
| Branch | Owner (lane/thread) | Scope | Tip or landed SHA (date) |
|---|---|---|---|
| goat/25447639 | Part 6 security lane | vault + browser/phone fill reservation | see PR (2026-12-09) |

## Verification Proofs
On the branch tip (2026-12-09):
- `cargo test -p goat2-host-secrets` -> 149 passed (new: plain sign-in hold/restore/spend, failed fill
  spends, device hold and refusals). Red proof: with the in-flight check removed from `read_ref`, the
  hold test fails.
- `cargo test -p goat2-host-screen --lib` -> 334 passed. Red on 7cc3109adb:
  `tab_fill_secret_refused_before_typing_keeps_one_use_ref`,
  `a_device_fill_refused_after_resolving_keeps_the_ref`. Red on d79698c8cb (before the round 1 fix):
  `tab_fill_secret_refused_after_the_page_may_hold_the_value_spends_the_ref`. Red on bcf0833937
  (before the round 2 fix): `tab_fill_login_answered_none_spends_the_ref`.
- `cargo test -p goat2-phone` -> 66 passed.
- `cargo clippy -p goat2-host-secrets -p goat2-host-screen --all-targets -- -D warnings`, `cargo fmt --check`,
  `cargo check -p goat2-host-core -p goat2-host --all-targets`, `pnpm check:ratchets`,
  `python3 scripts/v1-lift.py --check`, `node scripts/check-discipline.ts origin/goat2 HEAD` -> pass.

NOT RUN: `cargo test --workspace`; Electron desktop fill tests (no desktop code changed); a live
phone fill (switch off by default, mock driver only).

## Open Gaps
- P3: device refs are bound to the project scope, not to one app; binding a ref to an app bundle
  needs a `handoff.create` contract field (the `host_secret_fill` switch stays off until then).

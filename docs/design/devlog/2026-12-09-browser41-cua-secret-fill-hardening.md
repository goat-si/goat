# Browser 4.1: CUA value-write receipts and browser-helper secret-fill P0s

## Goal
A desktop text input or set value reads as confirmed only when the driver proved the value landed, and the headless
browser helper's secret, login and card fills hold the same four safety properties as the desktop: no secret in
script text, a per-origin gate with a history-bound fence, a cross-call delivery fence, and refusals that keep a
one-use ref only when nothing was typed.

## Baseline & Audit Evidence
Baseline `origin/goat2` d04009cf6b (2026-12-09).

- Observed (red test on d04009cf6b): `driver_result("type_text", {effect: "confirmed"})` read as `Confirmed`
  (`crates/goat2-host-cua/src/cua/desktop/driver_replies.rs` `driver_result`, and
  `action_outcome.rs` `action_result_from_driver`): a bare confirmation with no read-back passed as proof.
- Inferred from the pinned driver source (goat-cu `cua-driver-core/src/action_record.rs`
  `legacy_has_publishable_readback`; `platform-{macos,linux,windows}/src/tools/{type_text,set_value}.rs`): the
  driver publishes a confirmed `type_text`, `type_text_chars` or `set_value` only with `verified: true` or a
  `value_readback` evidence entry, so requiring that proof on the host downgrades no honest reply.
- Observed (red tests on d04009cf6b, `apps/browser-helper/test/secretFillP0.test.ts`):
  (c) the selector and no-target fill paths wrote the secret into `Runtime.evaluate` script text;
  (a) a filled value split across two replies, two fields of one reply, or a reply boundary reached the agent, and a
  tab title holding it passed through `status`;
  (b) after a fill, navigating away and back to the filled history entry left the tab unfenced, and a cross-origin
  navigation that committed while the fill awaited a CDP call did not stop the fill;
  (d) a page without CDP still filled through script text.
- Observed: the host side of (d) was already fixed by #4803 (8d3ff87874): pre-flight refusals in
  `crates/goat2-host-screen/src/screen/tabs/secret_fill.rs` run before the vault is read, and only
  `REFUSED_BEFORE_TYPING` codes put a ref back. New host tests pin it; removing `unsupported_op` and
  `origin_mismatch` from that list makes them fail (mutation run).
- Reference behaviour: `apps/desktop/src/preview/automation/DeliverySession.ts` (delivery fence) and
  `AutomationSecretFence.ts` (`withOriginGate`, loaderId + historyEntryId records, `combinePrePostDoc`).

## Decisions
- CUA: `VALUE_WRITE_TOOLS` (`type_text`, `type_text_chars`, `set_value`) confirm only with `verified: true` or an
  evidence item of kind `value_readback`, `accessibility_readback` or `browser_readback`; `verified: false` always loses.
  Otherwise the receipt is `unverifiable` with `driver:value_readback=missing`, `write_indeterminate` and
  `use_different_tool`. Clicks, keys and readers that do not know the tool are unchanged.
- CUA tree confirmation (A-Gate round 1 P1): `confirm_by_tree` promotes a value write the driver read back as
  unchanged only when a changed row's text or name holds the written value (compared in memory, never put into
  evidence); any other tree change makes it `unverifiable`. Pointer actions keep the promotion on any change.
- Helper (c): fills run static in-page functions through `Runtime.callFunctionOn` with the origin, values and selector
  as call arguments; no fill uses `evaluateExpression`; no CDP refuses `unsupported_op`. A throw after a field was
  touched answers `uncertain` in page and `unknown/lost_channel` to the host.
- Helper (b): fills and `evaluate` share `TabGuardStore.withOriginGate`; the fill re-checks deadline, live origin and
  taint after each await. The fence records loaderId and history entry id before and after; a reload or a return to
  a filled entry stays fenced (desktop parity; the old real-Chromium test that expected a reload to clear it now
  asserts the opposite and adds a back-navigation check); it fails closed when a document is unreadable, changes
  mid-fill, or the outcome is uncertain. A filled tab whose current history entry is unreadable stays fenced (A-Gate
  round 1 P1, desktop `isRecordCurrentlyActive` parity). Leaving a fenced document also fences the entries it added
  that no check saw (a pushState right before navigating away; found by a real-Chromium flake), and same-document
  navigations learn their entry. An evaluate whose page changed origin while it waited at the gate refuses
  `stale_generation`; a ref that no longer resolves refuses `stale_generation` before typing (C-Gate P2s).
- Helper (a): `DeliverySessions` ports the desktop's contiguous-tail and coverage rules for the values a fill writes
  (secret, password, card number, CVC, as on the desktop; usernames, names and expiry stay masking-only). Every `ok`
  reply except `screenshot` and `live_frame` is admitted in `TabManager.dispatchOperation` before the ledger records
  it. A refused read answers the reason; a refused effecting op answers `unknown/lost_channel`. Short forms (under 4
  characters, or 3 to 6 digits) match only as whole words, as the redactor and the desktop do (a real-Chromium test
  found a CVC matching inside a random port). Prefix projection (generic redaction padding) is not ported.
- Host gate: `crates/goat2-host-screen/src/screen/browser_helper/fallback.rs` still refuses fill ops for the helper backend
  (now pinned by a test). See Open Gaps.

## Active Branches/SHAs
| Branch | Owner (lane/thread) | Scope | Tip or landed SHA (date) |
|---|---|---|---|
| goat2_browser41-cua-secret-fill | Browser 4.1 security lane | CUA receipts + helper secret fill | see the PR head (rebased on fa78adffd9, 2026-12-09) |

## Reviews
Review SHAs are from before the rebase onto fa78adffd9 (same patches).
- C-Gate (Codex xai/grok-4.7 xhigh, round 1 on 87de521276..2f69084bd8): APPROVE, no P0/P1. P2s folded in: evaluate
  origin drift at the gate, stale ref spending a one-use secret. P2/P3 kept open: see Open Gaps.
- A-Gate (Codex xai/grok-4.7 xhigh, round 1): REQUEST_CHANGES with two P1s (tree promotion of value writes; unreadable
  history failing open, then a screenshot could show the value). Both fixed in 3cde27da62 with red tests (mutation
  runs fail them). Round 2 on 87de521276..3cde27da62: APPROVE, both P1s closed, no new P0/P1; its note that the
  left-behind-entry test passed only through a learned loader exposed wrong test data, fixed with a mutation proof.
  Recommended keeping the `fallback.rs` helper gate closed.

## Verification Proofs
On the branch rebased onto `origin/goat2` fa78adffd9 (2026-12-09):
- `cargo test -p goat2-host-cua` -> 713 passed, 8 ignored. Red on d04009cf6b:
  `a_value_write_confirmed_without_read_back_evidence_is_unverifiable`. Mutation (any tree change confirms) fails
  `a_value_write_is_confirmed_by_the_tree_only_when_a_changed_row_holds_the_value` and
  `window_not_key_type_text_readback_is_reused_by_tree_confirmation`.
- `cargo test -p goat2-host-screen --lib` -> 345 passed (new: `tab_fill_secret_host_preflight_refusals_keep_one_use_ref`,
  `tab_fill_secret_helper_refusals_before_typing_keep_one_use_ref`,
  `fallback_helper_backend_refuses_secret_fills_before_any_value_leaves_the_host`).
- `cargo clippy -p goat2-host-cua -p goat2-host-screen --all-targets -- -D warnings`, `cargo fmt --all --check` -> pass.
- `apps/browser-helper`: `pnpm typecheck` pass; `pnpm vitest run` -> 147 passed, real headless Chromium tests included.
  `secretFillP0.test.ts`: 6 of 7 original behaviour tests red against the d04009cf6b helper source; the origin-gate,
  unreadable-history and left-behind-entry tests fail under mutation; the word-boundary test is red before its fix.
- Flake check: 40 full helper runs under 4x parallel load clean after the A-Gate fixes. The two real-Chromium flakes
  seen earlier were explained and fixed: a CVC matching inside a random port (word-boundary rule) and a pushState
  entry the fence never learned (left-behind entries).
- `pnpm check:ratchets`, `python3 scripts/v1-lift.py --check`, `node scripts/check-discipline.ts origin/goat2 HEAD` -> pass.

NOT RUN: `cargo test --workspace` and `cargo clippy --workspace` (only the two touched crates); live desktop CUA against a
real app (the change is in reply reading, covered by unit tests and the pinned driver source); the Electron desktop
fill path (unchanged).

## Open Gaps
- The helper gate stays closed until an owner decides to route fills to the helper; the helper side now holds the
  four invariants under test.
- P2 (C-Gate): `clearThread` drops the thread's masking values, which screenshot and live-frame redaction read, while
  the delivery fence keeps its values; a later screenshot of a fresh context no longer masks them. Delivery sessions
  live until `clearAll` or the 512-thread cap (then that thread fails closed with `redaction_history_lost`).
- P2 (A-Gate): a page that writes a re-encoded value (base64) into its title passes `list_tabs`; the same accepted
  residual as the desktop delivery session (only verbatim, JSON, URL, form and digit forms are tracked).
- P3 (C-Gate): a fill does not read the value back (a controlled input that restores its old value still reads as
  complete; GOAT 1 `fenceState` re-reads); the in-page call starts with at least 100 ms left; on its deadline
  `Runtime.terminateExecution` stops all of the page's running script.
- Learning the entries a filled document added runs after the navigation event, so a check that races it can miss
  one; the entry is still learned before anyone can navigate back to it.

# Phone waitStable window, element-less frames, stale secure boxes and phone-use field guidance

## Goal

Close three Wave 18 P2 items in `crates/goat2-phone` (#5244, #5243 follow-ups from
[2026-12-11-wave18-regression-audit.md](./2026-12-11-wave18-regression-audit.md)) and add two field-proven rules to the
`phone-use` built-in skill:

1. `waitStable({ stableMs, timeoutMs })` with `stableMs == timeoutMs` (or close to it) settles on an unchanging screen.
2. Frames with nothing to compare (no elements, only chrome, malformed tree) never count as a stable layout.
3. A fresh foreground probe that reads a complete tree without a secure element clears the stale secure box, so a
   swipe across where a password field used to be is not refused until the next `observe()`; a probe without a readable
   tree still keeps every box (fail closed).
4. Skill: `observe()` after `openApp()` before `swipe()`; tap the trailing switch knob or its ref on full-width switch rows.

## Baseline & Audit Evidence

Baseline `origin/goat2` at `853902ddd3`. Inferred from reading code on that commit:

- `crates/goat2-phone/src/wait.rs` `wait_until_stable`: the window started when the first matching observation
  returned (`still_since = now`), and settling needed `now - still_since >= stable_ms` before the deadline
  `started + timeout_ms`. With `stableMs == timeoutMs` that is never true; with slow observations (1.5-2.4 s on iOS)
  any `stableMs` within one observation of `timeoutMs` also timed out.
- `wait_stable_fingerprint` reduced a frame without content elements to `meta|<bundle>|<orientation>`, so two
  different loading or blank screens of one app matched; it also ignored element `text`.
- `crates/goat2-phone/src/adapter/state.rs` `merge_background_probe_into_cache` replaced cached secure boxes only when
  the probe found secure boxes or a secure screen, so a probe showing none kept the old ones; and
  `crates/goat2-phone/src/adapter/input.rs` screened default flick and atomic place/edge sidecar swipes against that
  cache before the probe ran. `parse_cached_observation` (`crates/goat2-phone/src/swipe.rs`) read only `isSecure` (not
  `is_secure`) and accepted non-finite bounds, which `segment_intersects_box` then ignores.

## Decisions

- Lead (this lane): a layout's window starts when the observation that first returned it **began** (the first poll
  begins at the wait's start). At the deadline the wait settles when that window reaches `stableMs`, the layout was
  seen on at least two frames, its last frame is no older than one poll interval plus the slowest observation of this
  wait (a hung observation cannot stand in for the end of the window), and the host curtain epoch is unchanged since
  that frame. The gap after the last frame is the same sampling gap that already exists between any two frames.
  Rejected: refusing `stableMs >= timeoutMs` (the brief calls it a reasonable request) and letting a final observation
  overrun `timeoutMs`.
- Frames without comparable elements restart the window and are counted in `elementlessPolls` on `wait_timeout`; the
  skill tells agents to use `observe({ screenshot: true })` on blank or video screens. No screenshot hashing: it would
  add a per-poll image capture with its own privacy checks.
- Review round 1 P2s fixed here: the deadline freshness bound uses the latency of the run's last frame (one slow
  earlier observation no longer excuses a later hang), and the fingerprint includes non-secure element `value` (a
  flipping switch is not settled). Kept as a documented tolerance: the window counts from the start of the first
  observation, so it can overstate the layout's age by at most that observation's latency.
- Secure boxes: a probe's list is complete only when `truncated` and `elementsMalformed` are absent or `false`,
  every entry is an object carrying a boolean `isSecure` or `is_secure` (null, missing or any other type is not
  proof), and every secure element has finite bounds. A complete probe replaces the cached boxes (including with
  none); any other probe adds its boxes to the cached ones, and a swipe that needs fresh boxes is refused
  `policy_denied` (nothing sent) on it, crossing a known box or not, since an unread entry could be a new password
  field (review round 1 P1; round 2 P1 tightened null and missing flags).
  Sidecar swipes are screened once, inside `act_with_locked` after the probe (or against the caller's observation on
  the fast path, as before); in-process devices keep the pre-dispatch cache check. After an app switch the swipe is
  now refused `foreground_changed` (re-observe) instead of `policy_denied` for a box from the previous app.
- Test expectation changed: `sidecar_wait_stable_fails_closed_on_curtained_receipt_or_host_curtain`
  (`crates/goat2-phone/src/wait_sidecar_tests.rs`) fed element-less "clear" frames and expected them to settle; its
  clear frame now carries one element. Every curtain assertion is unchanged.

## Active Branches/SHAs

| Branch | Owner (lane/thread) | Scope | Tip or landed SHA (date) |
|---|---|---|---|
| `goat2_fix-phone-waitstable-secureboxes-skill` | Phone Wave 18 P2 lane | `crates/goat2-phone`, `crates/goat2-host-skills/src/skills/phone_use.rs`, this entry | see PR (2026-12-11) |

## Verification Proofs

- Review round 1 (Codex `gpt-6.1-terra` high, read-only, head `dee855dfe3`): P0 0, P1 1 (incomplete probe tree
  treated complete). RED for the fixes on `dee855dfe3`: `an_incomplete_probe_refuses_swipes_and_never_clears_a_known_secure_box`
  (null-entry probe let the swipe through), `an_earlier_slow_observation_does_not_excuse_a_hang_at_the_deadline` (settled)
  and `a_changing_element_value_never_settles` (settled); GREEN after.
- Review round 2 (same reviewer, head `9f85d9093c`): P0 0, P1 1 (`isSecure: null` and string `truncated` still
  counted as complete). RED on `9f85d9093c`: `secure_box_completeness_needs_explicit_boolean_flags` and the null /
  missing `isSecure` cases of `an_incomplete_probe_refuses_swipes_and_never_clears_a_known_secure_box`; GREEN after.
  Round-2 P2 kept as a documented tolerance: a hang shorter than the last frame's own latency is indistinguishable
  from a slow observation in flight, so the deadline settle can still cover it.
- Live, pinned `agent-iphone v0.1.0-alpha.13` darwin-arm64 (SHA-256 matches `crates/goat2-phone/src/pin.rs`) under
  `serve --mock` on a scratch socket, temporary test not committed: a `background: true` observe returns the full
  tree (2 object elements with boolean `isSecure` and finite bounds, no `truncated`), so the probe counts as complete.
  On the mock's locked screen `Goat2PhoneAdapter` answered waitStable `1000/1000` Refused `privacy_curtain_active`
  and both swipes Refused `device_locked`, nothing sent.
- RED on `853902ddd3` + new tests (`cargo test --locked -p goat2-phone -- wait_stable_tests a_cleared_probe_drops`): 6
  failed, 2 passed. `a_stable_window_equal_to_the_timeout_settles_on_an_unchanging_screen` and
  `a_stable_window_close_to_the_timeout_absorbs_observation_latency` ended `wait_timeout`;
  `frames_without_comparable_elements_never_settle`, `text_only_elements_that_keep_changing_never_settle` and
  `a_screen_after_an_elementless_splash_settles_from_its_own_first_frame` settled at 200-380 ms;
  `a_cleared_probe_drops_a_stale_secure_box_and_an_incomplete_probe_keeps_it` was refused `policy_denied` after the
  cleared probe. Guards that already passed: `a_change_inside_a_whole_window_wait_times_out`,
  `a_hung_observation_at_the_end_of_the_window_never_settles`.
- GREEN: `cargo test --locked -p goat2-phone` 118 passed, 0 failed. `cargo test --locked -p goat2-host-skills` 57 passed.
  `cargo clippy --locked -p goat2-phone -p goat2-host-skills --all-targets -- -D warnings` and `cargo fmt --all -- --check`
  clean.
- `cargo test --locked -p goat2-host-screen`: 546 passed, 1 failed:
  `screen::tabs::tests::leapfrog::text_label_placeholder_and_test_id_locators_resolve_through_the_read_only_chain`
  (browser `tab_evaluate` `redaction_refused`); it fails the same way with this change stashed on `853902ddd3`, so it is
  not from this change (browser lane).
- NOT RUN: physical iPhone or Android device; the unlocked path on the pinned mock daemon (unlocking it needs its
  vault-backed fill-secret flow). The unlocked behavior is proven against the in-crate fake sidecar and paused-clock
  observation fakes.

## Open Gaps

- The switch-knob rule is field guidance; the host does not redirect a row-centre tap to the knob.
- waitStable cannot prove stability on a screen without elements; a pixel comparison would need its own privacy design.

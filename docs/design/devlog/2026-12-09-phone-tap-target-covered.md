# Phone ref tap refused with target_covered under the keyboard (issue #4777)

## Goal

`phone.tap('@eN')` on an element that is visible and not under the software keyboard lands, even when
the snapshot also holds a full-screen container (the iOS `tab` element, 0,0 402x874) that encloses it.
A target that really sits under the keyboard, an alert, a sheet or another control stays refused with
nothing sent.

## Baseline & Audit Evidence

- Baseline `fff2ea7890` (goat2). Reported in #4777: `phone.tap('@e3')` on the "Pair a machine" header
  button (346,66 36x36) refused twice with `phone_refused` / `target_covered`; `phone.tap({x:364, y:84})`
  landed. iOS 27.0 simulator, keyboard up.
- Observed: `target_covered` appears nowhere in this repository. `crates/goat2-phone/src/adapter.rs` sends a
  ref tap to the `agent-iphone` sidecar unchanged and `crates/goat2-host-screen/src/screen/phone_engine.rs`
  (`map_receipt`) passes its `error_code` through as the raw code. The check lives in the closed sidecar.
- Observed: the pinned sidecar binary (release `v0.1.0-alpha.10`, linux-x86_64, SHA-256 matching
  `crates/goat2-phone/src/pin.rs`) holds `target_covered` with "target center point is obscured by a
  higher-layer window element" / "... by an overlapping UI element", followed by the role strings `group`
  and `container`. `v0.1.0-alpha.11` adds "... by a higher-paint-order UI element". Inferred: the
  sidecar hit-tests the target's center against every other element and exempts only `group` /
  `container`, so a full-screen `tab` covers every element on screen. The sidecar source repository is
  not reachable from this lane, so the sidecar itself is unchanged here.
- Observed (`agent-iphone observe --mock`): observe elements are a flat list in tree order with
  `elementRef.refId`, `role`, `bounds`, `enabled`, `isSecure`; no parent links or window layers.

## Decisions

- GOAT rechecks the sidecar's `target_covered` refusal of a ref tap on the same snapshot
  (`crates/goat2-phone/src/cover.rs`) and, only when the verdict is clear, taps the element's center
  through the existing point-tap path (`tap_point` in `phone_engine.rs`). The reply carries
  `refId` and `coverRecheck: { sidecarRefusal, ignoredContainers }`.
- Over the target's center, set aside: the target's own label/icon/wrapper inside its bounds; a
  layout container (`navigation_bar`, `other`, `group`, `*layout`, ...) that encloses the target and
  comes before it in tree order (an ancestor; React Native puts full-screen `other` roots there);
  a window root (`tab`, `tab_group`, `window`, `application`) that encloses the target and spans
  the whole screen, before or after it. Refusal kept for: any modal surface (alert, dialog, sheet,
  popover, modal, menu) anywhere in the snapshot, since the sidecar refuses under a higher window
  layer whatever the list order; the keyboard band (top of the highest keyboard/key element down,
  gaps included); a control inside the target; any other container drawn after the target, a
  full-screen `other` / `view` / `FrameLayout` included; anything else over the center.
- The recheck refuses to judge (refusal kept) without the exact snapshot the tap resolved against, on a
  truncated or malformed tree, a locked or secure screen, an active privacy curtain or taint, and for a
  missing, duplicate, disabled, secure or degenerate target.
- Only same-window refusals are rechecked: the refusal's `detail.reason` must be the sidecar's
  "obscured by an overlapping UI element" (alpha.10) or "obscured by a higher-paint-order UI element"
  (alpha.11) text. "Obscured by a higher-layer window element", a missing or an unfamiliar reason keeps
  the refusal: a snapshot carries no window layers, so an ancestor cannot be told apart from an overlay
  in another window. Observed: the alpha.10 mock (`agent-iphone act --mock --grant --batch`) puts the
  refusal text in `detail.reason`. The #4777 report does not record which reason it got; if it was the
  higher-layer one, only a sidecar change fixes it.
- Scope: single ref taps. `phone.batch` tap steps and ref `phone.type` still get the sidecar's verdict
  unchanged; the sidecar's own rule should exempt enclosing containers upstream.

## Verification

- Red first (unchanged production code, test added): `cargo test -p goat2-host-screen --lib tap_cover_tests`
  failed `ref_tap_on_header_button_above_keyboard_lands_despite_full_screen_tab_container` with
  `phone_refused` / raw `target_covered` (the #4777 symptom); the keyboard and stale-snapshot negatives passed.
- After the fix: `cargo test -p goat2-phone -p goat2-host-screen`: 77 and 338 passed, 0 failed.
- Review round 1 (Codex `xai/grok-4.7`, xhigh): two P1s, both fixed. A later full-screen generic
  container (`other`, `view`, `FrameLayout`) was set aside, and an earlier enclosing alert or sheet
  counted as the target's ancestor. The new tests
  `a_full_screen_generic_container_drawn_after_the_target_keeps_the_refusal` and
  `a_modal_that_comes_before_and_encloses_the_target_still_keeps_the_refusal` failed on the round-1
  `cover.rs` and pass after.
- Review round 2 (same reviewer): both round-1 P1s closed; one P1 left: an earlier full-screen generic
  container in a higher window layer was still set aside as an ancestor. Fixed forward (no third
  round) with the same-window reason gate above;
  `a_higher_layer_or_unexplained_cover_refusal_is_kept_and_sends_nothing` failed on the round-2 code
  and passes after.
- Gates and review results are in the pull request description.

NOT RUN: a live iOS simulator or Android device run of the #4777 screen (this lane runs on Linux).

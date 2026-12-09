# R3 Windows computer use: app engine wiring and Windows input guards

## Goal

On Windows, the host's computer use app engine answers every Windows guard the pinned driver
raises with an honest, typed result, and refuses input to a higher-integrity window before
anything is sent:

1. UIPI pre-refusal: input aimed at a window whose process runs at a higher integrity level or
   elevated is refused by the host before the driver call, as Tier 1 `elevated_window_restricted`
   (ask the person, nothing sent).
2. `SendInput` swallow detection: when Windows swallows synthesized input, the result is a Tier 1
   refusal (`input_swallowed`, nothing delivered), never a success and never a retryable Tier 2
   pass-through.
3. `WDA_EXCLUDEFROMCAPTURE`: a target that asks Windows to keep it out of captures gets an honest
   `capture_excluded` refusal pointing at the accessibility tree, instead of a black frame or a
   generic refusal.

## Baseline & Audit Evidence

Baseline: `origin/goat2` @ `124cbe6f2` (2026-12-08). Driver pin: `crates/goat2-host-cua/src/cua/pin.rs`
(`GOAT_CU_COMMIT` `0c667f0b`, release `cua-driver-rs-v0.73.1-goat.6`); its source was read from the
pinned contract checkout (inferred from reading code).

- Driver Windows refusal codes (pinned source, `rust/crates/platform-windows`):
  `input_refusal.rs` defines `target_elevated`, `input_preflight_failed`, `window_occluded`,
  `point_outside_desktop`, `capture_excluded`, `save_panel_restricted`, all shaped
  `{status:"refused", code, effect:"refused", effect_started:false, nothing_sent, refusal:{code, reason, ...}}`;
  `input/uipi.rs` `decide()` refuses `integrity_higher` / `target_elevated` /
  `target_token_access_denied` unless the driver holds uiAccess; `input/swallow_probe.rs` returns
  `{code:"sendinput_swallowed", effect:"refused"}`; `input/delivery.rs` `refusal_with_cause` returns
  `background_uipi_blocked` / `background_occluded`; `terminal.rs` returns `input_delivery_unavailable`;
  `keyboard_dispatch.rs` reports short `SendInput` ("inserted only N of M") as a write chain whose
  effect is `refused` (nothing inserted) or `unverifiable` (some inserted).
- Capture exclusion: the driver applies `WDA_EXCLUDEFROMCAPTURE` to its own overlay for the length of
  each desktop capture (`overlay.rs` `CaptureExcluder`, policy always-exclude) and reports
  `agent_overlay_capture` only on `get_desktop_state`, which GOAT's manifest does not offer
  (`crates/goat2-host-cua/src/cua/manifest.rs:98`). The desktop Mini HUD already calls
  `setContentProtection(true)` (`apps/desktop/src/cua/ComputerUseMiniHud.ts:769`, deleted 2026-12-09: main.ts never built that HUD), which is
  `WDA_EXCLUDEFROMCAPTURE` on Windows. The host itself owns no Windows overlay window.
- Host before this change (observed with `rg` on the baseline): none of the codes above appear in
  `crates/goat2-host-cua/src`. They reach `classify_driver_error`
  (`crates/goat2-host-cua/src/cua/desktop/driver_replies.rs`) and fall to the Tier 2
  `driver_refused` default, so a UIPI block or swallowed input reads as a retryable operational
  refusal. The host's UIPI arm matches `uipi_blocked` / `uipi_elevation_mismatch` / `elevated_window`,
  which the pinned driver does not emit.
- No host-side UIPI preflight exists: `send_input_raw` (`crates/goat2-host-cua/src/cua/engine/gate.rs`)
  goes from the gates straight to `driver.call_envelope`.

## Decisions

1. Map the pinned driver's Windows codes in `classify_pre_dispatch_refusal_code`:
   `target_elevated`, `input_preflight_failed`, `background_uipi_blocked` join the UIPI arm
   (`elevated_window_restricted`, `appNotAllowed`, ask user, Tier 1);
   `sendinput_swallowed` -> new `input_swallowed` (`targetRefused`, ask user, Tier 1: Windows only
   swallows input across a security boundary such as UIPI, a secure desktop or a lock, and retrying
   cannot help); `capture_excluded` -> `capture_excluded` (Tier 2, use a different tool: the tree, or
   bring a minimized window to the front); `window_occluded` / `background_occluded` join the
   background containment group; `point_outside_desktop` joins `invalid_argument`;
   `input_delivery_unavailable` joins the unsupported group. The raw driver code stays in `detail`.
   Tier and recovery tables (`refusal_routing.rs`, `action_outcome.rs`) get the same codes.
2. Host UIPI preflight in a new `crates/goat2-host-cua/src/cua/uipi.rs`: a pure `decide(own, target)`
   mirroring the driver's rule, and on Windows a token probe of the bound window's pid
   (`OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION)`, `OpenProcessToken(TOKEN_QUERY)`,
   `TokenIntegrityLevel`, `TokenElevation`, `TokenUIAccess`). Wired in `send_input_raw` after the
   gates and before any overlay, cursor or driver call. Refuses on a higher integrity, an elevated
   target from an unelevated host, or a target token the host may not read (access denied). A process
   that is gone or a probe that fails for another reason defers to the driver, which keeps its own
   fail-closed preflight; the host check is defense in depth and never the only gate. Off Windows the
   probe answers "no facts" and nothing is refused (UIPI does not exist there).
3. Plan audit (Terra xhigh, 2026-12-08), all three P1s taken: (a) `action_result_from_driver` let
   `status: "refused"` outrank an explicit `effect`, so the driver's Esc-aborted Windows stroke
   (`{status:"refused", effect:"partial", inserted:2}`) read as nothing sent; an explicit effect now
   wins (the lease proxy rule `driver_outcome.rs` already used). `window_occluded`,
   `background_occluded` and `background_uipi_blocked` stay out of `PRE_DISPATCH_CODES` because
   activation assist input or an interrupted background stroke can precede them. (b) Live control
   (`engine/live_providers.rs`) calls the driver directly, so the preflight runs there too
   (`not_allowed` with the refusal sentence). Launch is a process start without a bound window and
   gets no preflight. (c) Whose token: the host runs the driver as its own `asInvoker` child with
   `uiAccess="false"` (the uiAccess worker never sends input), so the host token is the driver token;
   the preflight also resolves the window's live owner from the HWND, so a stale or reused bound pid
   is never probed.
4. Code review r1 (Terra xhigh): no P0/P1. P2 fixed: the preflight runs right after `gate()`, before
   the lease use, session touch, cursor badge, overlay and input span. P3 fixed: the Windows-only
   System-process test follows the facts the runner can read. Recorded divergence: GOAT 1
   (`packages/v1/shared/src/computerUseActions.ts:368-369`) gives a refused status precedence; GOAT 2
   now lets an explicit effect win, which is the safer reading for partial input.
5. No host-side capture-report consumer: `agent_overlay_capture` only rides `get_desktop_state`, which
   GOAT does not offer, so a parser would be an unwired path.

## Active Branches/SHAs

| Branch | Owner (lane/thread) | Scope | Tip or landed SHA (date) |
|---|---|---|---|
| `goat2_r3_windows_cua_engine` | R3-WIN-CUA lane (cc-12) | this entry | one commit on `origin/goat2` `806ad5172` (2026-12-08) |

## Verification Proofs

Observed on the branch tree (base `806ad5172`), Linux x86_64:

- `cargo test -p goat2-host-cua --lib` -> 609 passed, 0 failed, 7 ignored. New:
  `cua::uipi::tests::*` (5), `driver_replies::structured_refusal_tests::pinned_windows_driver_refusals_route_honestly`,
  `action_outcome::tests::an_explicit_effect_outranks_a_refused_status`.
- `cargo clippy -p goat2-host-cua --tests --no-deps -- -D warnings` -> exit 0.
- `cargo check --workspace --tests` -> exit 0.
- `cargo fmt --all --check` -> exit 0.
- `pnpm check:ratchets` -> exit 0; `node scripts/check-discipline.ts` -> 0 findings;
  `python3 scripts/check-layers.py --manifests` -> ok, 49 crates, 0 violations.

NOT RUN: Windows compile, clippy and runtime (no Windows target on this Linux machine; toolchain
changes are owner-only). The `#[cfg(windows)]` FFI in `uipi.rs` and its test
`windows_probe_reads_real_tokens` were reviewed by reading only. Needed on a Windows machine:
`cargo clippy -p goat2-host-cua --tests --no-deps -- -D warnings` and
`cargo test -p goat2-host-cua --lib uipi`, then a live check that an elevated target (an
Administrator Notepad) is refused before any input and a medium one still works.

## Open Gaps

- P1 until run: Windows compile and the live proof above (the coordinator's Windows box).
- P2: `engine/call.rs` binds the overlay target and starts cursor tracking before `send_input_raw`,
  so a UIPI-refused input can still flash the cursor; move the preflight into `call_inner` if that
  shows on Windows.
- P3: an `InputRefused` with `nothing_sent: false` (activation assist input sent before a late
  refusal) still reads as refused with `effect_started: false`, as the driver says; the host does
  not surface the assist input separately.

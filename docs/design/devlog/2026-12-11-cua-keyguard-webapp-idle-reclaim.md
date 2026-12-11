# CUA key guard, WebApp shim, vault exclusion and idle reclaim hardening

## Goal
Agent key input can no longer send a destructive or session-escaping system shortcut on macOS,
Windows or Linux unless the person asked for it, whatever spelling, keysym or hidden character
names the chord. Browser-hosted web app shims stay outside the desktop app surface. Every vault
and one-time-code app is excluded and masked the same way on the host and in the macOS helper.
A refusal for a hard-denied app stops the cell. An app approval prompt left open by an ended turn
no longer keeps the computer-use driver alive forever.

## Baseline & Audit Evidence
Baseline `origin/goat2` at `c216b865b0` (2026-12-11). Read in code (inferred unless marked):

- The brief's items 2 and 3 had landed already: the Safari/Orion WebApp refusal in #5151
  (`crates/goat2-host-cua/src/cua/desktop/webapp_shim.rs`, called from bind, launch, approval and
  input admission) and `IdleReclaimTracker` wired into `engine/idle_reclaim.rs` in #5181.
- `guards/keys.rs` `canonical_modifier` knew 10 spellings and dropped any other, while the pinned
  driver's `parse_modifier_token` also accepts `lcmd`, `rctrl`, `ctrl_l`, `left_alt`, `opt`,
  `menu`, `mod1`, `mod4`, `logo`, `windows` and more: `press_key({key:"q", modifiers:["lcmd"]})`
  passed the cmd+q block. Observed RED: `system_shortcuts_are_refused_on_every_os`.
- The Linux driver presses `keysym:0x..` as written and the Wayland path hands unknown names
  (`Sys_Req`, `Terminate_Server`, `XF86Switch_VT_1`) to the keyboard tool; the guard matched names
  only. Observed RED: `numeric_keysyms_cannot_bypass_the_shortcut_guard`.
- Zero-width and bidi marks in key or modifier names hid chords. Observed RED:
  `hidden_characters_cannot_bypass_the_shortcut_guard`.
- No Win/Super+L, Ctrl+Alt+Backspace, Ctrl+Alt+F1..F12, SysRq, power or sleep keys, Cmd+Tab or
  Cmd+Space in `guards/shortcuts.rs`.
- Chromium-family installed web apps (`<browser bundle>.app.<id>`) host their windows in a shim
  process, so the browser surface guard keyed on the browser bundle never applied. Observed RED:
  `webapp_shims_with_hidden_characters_or_chromium_hosts_are_refused`,
  `webapp_shim_windows_count_as_browser_surfaces`.
- Keeper, Enpass and Yubico Authenticator were missing from `manifest.rs` and the helper's mask
  list; the helper matched exact ids only. Observed RED: `every_vault_and_one_time_code_app_is_excluded`,
  `excluded_bundles_synced_with_manifest_and_cross_platform_sensitive_apps`.
- `hard_denied_app` fell to Tier 2 in `refusal_routing.rs`. Observed RED:
  `two_tier_classification_matrix_and_os_neutral_save_panel`.
- `pending_approvals` was cleared only by the agent retrying the same app or by emergency stop,
  and the idle loop counts it as busy with no deadline. No production code calls the engine's
  `on_turn_ended` (review round 1, confirmed by search), and app leases of ended runs are freed
  lazily (expiry, or `desk.run_active` in `engine/gate.rs`), so nothing ever cleared a prompt
  left open by an ended run. Observed RED: `idle_reclaim_drops_approval_prompts_left_by_ended_runs`
  ("the ended run's prompt is dropped").

## Decisions
- Reuse the existing Tier 1 refusal `destructive_shortcut_requires_flag` (override
  `destructive: true`) for every new chord; no new wire code.
- Match per host OS (`HostOs::current`): the driver runs on the host's machine. Super+L and Alt+Tab
  are refused on Windows and Linux only (Cmd+L is the macOS address bar); Ctrl+Alt+Backspace,
  Ctrl+Alt+F1..F12 and Alt+Print on Linux only. Ctrl+Alt+L (a common IDE reformat chord) stays
  allowed.
- Hidden characters are removed only for matching; a token that is one control character keeps its
  key meaning (`\u{7f}` is Delete) so stripping cannot erase the final key of a chord.
- `unicode-general-category` (already a workspace dependency) added to `goat2-host-cua`;
  recorded in `docs/structure/40_deps.md`.
- New vault names are whole-word matched beside the existing name pattern, leaving its literal
  line untouched.
- The idle loop drops pending approvals whose thread has no active run (`desk.run_active`, the
  test call admission already uses for stale leases), rechecking every 30 s while any prompt is
  open; the badge recomputes on the next call (`engine/gate.rs`). A first version cleaned up in
  `on_turn_ended`; it was reverted after review because nothing calls that hook in production,
  and wiring the daemon `turn_ended` RPC from host-core is a separate change. The loop reads the
  tracker's own deadline.
- Unicode keysyms naming a space or control character resolve to that key (`U+0020` is Space).

## Active Branches/SHAs
| Branch | Owner (lane/thread) | Scope | Tip or landed SHA (date) |
|---|---|---|---|
| `goat2_p0-cua-keyguard-webapp-idle-reclaim` | P0 CUA hardening lane | items above | RED `c3682ef12f`, fix `939dc8c2cc`, review fix `5b6ede437b` (2026-12-11) |

## Verification Proofs
On `5b6ede437b` (Linux):
- `cargo test -p goat2-host-cua` -> 798 passed, 0 failed, 10 ignored.
- `cargo test -p goat2-host-skills` -> 57 passed, 0 failed.
- `cargo clippy -p goat2-host-cua -p goat2-host-screen --all-targets -- -D warnings` -> exit 0.
- `cargo fmt --all --check` -> exit 0.
- `pnpm check:ratchets` -> exit 0.
- `node scripts/check-discipline.ts origin/goat2 HEAD` -> 0 findings.
- RED run on `c3682ef12f` (new names stubbed to the old behavior): the nine tests named above failed,
  every other test in those modules passed.
- RED run of `idle_reclaim_drops_approval_prompts_left_by_ended_runs` and of the `U+0020` keysym
  cases on `939dc8c2cc` with the hook-based cleanup reverted: both failed; pass on `5b6ede437b`.
- Load proof: `idle_reclaim_drops_approval_prompts_left_by_ended_runs` 50 runs with
  `RUST_TEST_THREADS=4` and a busy loop on each of 16 cores -> 0 failures.
- `python3 scripts/check-layers.py --manifests` -> ok, 0 layer violations;
  `cargo check --locked -p goat2-host-cua -p goat2-host-skills --all-targets` -> exit 0.
- Independent review (gpt-6.1-terra, high): round 1 on `939dc8c2cc` found P1 (cleanup hooked to
  `on_turn_ended`, which has no production caller) and P2 (`U+0020` keysym); both fixed in
  `5b6ede437b`. Round 2 on `8153979854`: P0/P1 none, one P2 (below).

NOT RUN: `scripts/test-computer-use-helper.sh` (Swift helper tests need macOS; this lane ran on Linux).
NOT RUN: Windows and macOS hosts (`HostOs::current` branches are covered by OS-parameterized unit tests).

## Open Gaps
- P2 (review round 2): when the idle loop drops a stale prompt it does not refresh the cursor
  badge's waiting state; `engine/gate.rs` refreshes it on the next input, so with a live viewer
  holding the driver and no further input the badge can keep showing "waiting". Fix forward:
  refresh the badge from the cleanup and add a no-further-input test.
- P3: Ctrl+Alt+L locks some Linux desktops but is a common editor chord; left allowed.
- Swift helper tests to run on a Mac before or right after landing.

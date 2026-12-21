# Mobile New Task & Phone Use Bug Batch (`#6591`, `#6592`, `#6793`, `#6686`, `#6590`, `#6588`, `#6587`)

- **Date**: 2026-12-20
- **Branch**: `fix/mobile-new-task-and-phone-use-batch-20261220`
- **Base `origin/goat2` SHA**: `829cc85f6f3b391fb3d05bb7e280c85ac1f9bc6d`
- **Code commits**: `02f094ca0`, `94bbce1ed`, `011d92775`, `689ad492a`, `471128d84`

## 1. Vertical 4-Layer Wiring Summary

| Issue | Core / Host | Contract / Port | WS / Client Runtime / UI | Defaults / Recovery / Tests |
|---|---|---|---|---|
| `#6591` | N/A (client UI/presentation) | N/A | `ThreadComposer.tsx` resolves `machineTransportId(environmentId)` for upload queue & operate notice; `isComposerDeliveryDeferred` skips deferral on remote fleet drafts | Fleet New Task shows `Send` immediately; `composerSendPresentation.test.ts` |
| `#6592` | `AttachmentUploads::discard_draft_upload` (`_drafts` only, refuses `made_by`/`peer_owner`/`sent_at`/`bound_to`/`binding`); `goat2-host-core` `delete_attachment_upload_boxed` | `ClientFrame::DeleteAttachmentUpload` + generated `contracts-rs` schema/types/fixtures; `Command::DeleteAttachmentUpload` | `goat2-host-ws` `PhoneFramePolicy::Scope("orchestration:operate")`; `mediaMethods.ts` registers `WS_METHODS.attachmentsDelete` -> `delete_attachment_upload` | Idempotent `Ok`/`Discarded`; `NotFound`/`Swept`/`Sent`/`NotOwner` -> `attachment_not_found`; `uploads/tests.rs`, `remote_start_attachments_pen2.rs`, `mobileRpcMethods.test.ts`, `new-task-fleet-start.screen.test.tsx` |
| `#6793` | `Goat2PhoneAdapter` `PauseSource` provenance (`EmergencyStop > Operator > HumanTakeover > SidecarTransition`) + `clear_ephemeral_pause`; `DeviceService::close_if`/`shutdown_device_with_policy`/`erase_device`/`pause_device` | `PhoneEngineBridge::{pause_device,clear_ephemeral_pause}`; `PhoneEngine::clear_ephemeral_pause` + `RoutingPhoneEngine` forwarding | `PhoneDescribe` queries `lock_state` when `summary` omits locks; `handle_observe` reconciles `control.paused` + `pauseSource`; `pause_refusal` names provenance (only when `nothing_sent`) | Fail-closed local virtual-device eligibility; never clears `Operator`/`HumanTakeover`/`EmergencyStop` or physical phones; `phone_batch_regression_tests.rs`, `seam_tests.rs`, `phone_policy_reentrancy_tests.rs` |
| `#6686` & `#6588` | `goat2-phone/src/refusal.rs` expands `extract_embedded_policy_subcode` strict allowlist; `actions.rs` & `gestures.rs` normalize `policy_denied` receipts; `foreground.rs` retries transient `window_offscreen_transition`/`window_not_ready` (3x150ms, budget & curtain checked); `input.rs` adds `secure_element_blocked` detail code | `phone_engine_support.rs` (`policy_code`) & `phone_engine_refusals.rs` (`static_refusal_info` for `target_covered`, `protected_surface`, `approval_prompt_blocked`); `protected_surface` evicts screenshot cache | Surfacing distinct structured refusal codes and actionable `nextStep` instead of opaque `policy_denied` | Host-side fix complete; external `lidge-jun/agent-iphone` sidecar delta documented below |
| `#6590` | `cover.rs::find_safe_fill_focus_point` (editable text-input role allowlist, secure-role & modal/keyboard guards, avoids interactive child controls); `adapter/state.rs::safe_fill_focus_point` (requires `is_same_layer_cover_refusal`) | `PhoneEngine` `handle_type` fallback on same-layer `target_covered` (`tap_point` safe focus -> `LiveInputEvent::Text`, preserving `Effect::Unknown` honesty) | Avoids tapping inline attachment chips at composer center | Primary sidecar fix already shipped in `agent-iphone v0.1.0-alpha.19` (PR #81, repo pinned at `v0.1.0-alpha.21`); host defense-in-depth + tests in `cover_tests.rs` & `phone_batch_regression_tests.rs` |
| `#6587` | `adapter/state.rs::observe_sidecar_with_transition_retries` adds 1 bounded retry on strictly read-only `observe` `Refused + NotSent + transport_error` | Read-only observe path (non-tainting, curtain checks preserved) | Resilient against transient remote-view/system-picker socket drops | Primary sidecar fix already shipped in `agent-iphone v0.1.0-alpha.19` (PR #80, repo pinned at `v0.1.0-alpha.21`); host defense-in-depth + test in `phone_batch_regression_tests.rs` |

## 2. Per-Issue Disposition & External `lidge-jun/agent-iphone` Sidecar Notes

- **`#6591` (Fixed in `goat-si/goat`)**: Resolved upload-state key mismatch (`machineTransportId(environmentId)`) and remote-fleet New Task deferral in `ThreadComposer.tsx` + `composerSendPresentation.ts`.
- **`#6592` (Fixed in `goat-si/goat`)**: Wired `attachments.delete` -> `ClientFrame::DeleteAttachmentUpload` -> `AttachmentUploads::discard_draft_upload` end-to-end so paired-host draft uploads are cleaned up cleanly without warnings while preserving idempotent retries and isolation.
- **`#6793` (Fixed in `goat-si/goat`)**: Added pause provenance tracking, fail-closed virtual-device teardown recovery (`clear_ephemeral_pause`), single-source-of-truth `observe`/`describe` pause reporting, and active sidecar epoch fencing on `DeviceService::pause_device` without re-entrant `DeviceService::inner` lock deadlock.
- **`#6686` & `#6588` (Host-side fixed in `goat-si/goat`; sidecar follow-up documented)**:
  - Host fixes: structured subcode normalization on mutating `act`/`tap_point` receipts, transient `window_offscreen_transition`/`window_not_ready` retries in mutation foreground verification, explicit `protected_surface`/`approval_prompt_blocked`/`target_covered` refusal codes & `nextStep`, and `protected_surface` screenshot cache eviction.
  - External `lidge-jun/agent-iphone` sidecar delta (if still reproduced on `v0.1.0-alpha.21`+): emit structured `"policy denied (<code>): ..."` or `detail.code` (`protected_surface`, `approval_prompt_blocked`, `window_offscreen_transition`) instead of bare `policy_denied`, exempt in-app iOS attachment preview overlays (`GoatImageViewerNavigation` `.overFullScreen` / `QLPreviewController` `com.apple.quicklook.QuickLookUIService`) from protected-surface input blocking, and exempt in-app Inbox Focus approval buttons (non-OS prompts) from OS permission prompt blocking.
- **`#6590` (Pinned sidecar fix + host defense-in-depth in `goat-si/goat`)**: Primary fix shipped in `lidge-jun/agent-iphone` PR #81 (`v0.1.0-alpha.19`; `origin/goat2` is pinned to `v0.1.0-alpha.21`). Added host-side `safe_fill_focus_point` fallback on same-layer `target_covered` for editable non-secure text fields.
- **`#6587` (Pinned sidecar fix + host defense-in-depth in `goat-si/goat`)**: Primary fix shipped in `lidge-jun/agent-iphone` PR #80 (`v0.1.0-alpha.19`; `origin/goat2` is pinned to `v0.1.0-alpha.21`). Added 1 bounded read-only retry on `observe` `transport_error` (`ActionEffect::NotSent`) in `Goat2PhoneAdapter`.

## 3. Verification Results

- `cargo fmt --check`: PASS
- `cargo clippy --locked -p goat2-contracts -p goat2-phone -p goat2-host-assets -p goat2-host-device -p goat2-host-screen -p goat2-host-ports -p goat2-host-ws -p goat2-host-core --all-targets -- -D warnings`: PASS (0 warnings, 0 errors)
- `cargo test --locked -p goat2-contracts --test generated`: 7 passed, 0 failed
- `cargo test --locked -p goat2-contracts --test roundtrip inventory_covers_all_tags`: 1 passed, 0 failed
- `cargo test --locked -p goat2-host-assets --lib discard_forwarded_drafts_removes_only_unowned_unbound_draft_blobs`: 1 passed, 0 failed
- `cargo test --locked -p goat2-phone --lib -- issue_6793 issue_6686 issue_6590 issue_6587`: 5 passed, 0 failed
- `cargo test --locked -p goat2-host-device --lib issue_6793_close_clears_ephemeral_pause_for_unpaused_emulator_only`: 1 passed, 0 failed
- `cargo test --locked -p goat2-host-screen --lib -- issue_6793 issue_6686 issue_6590 sync_device_paused_and_control_disabled_never_provision_or_spawn_idle_sidecar`: 5 passed, 0 failed
- `cargo test --locked -p goat2-host-ports --lib issue_6793_real_wiring_pause_does_not_deadlock_and_preserves_sidecar_transition_provenance`: 1 passed, 0 failed
- `cargo test --locked -p goat2-host --test remote_start_attachments_pen2`: 6 passed, 0 failed
- `pnpm --dir packages/contracts-rs typecheck`: PASS
- `pnpm --dir packages/client-runtime typecheck` & `vp test run src/goat2/mobileRpcMethods.test.ts`: PASS (16/16)
- `pnpm --dir apps/mobile typecheck` & `vp test run src/features/threads/composerSendPresentation.test.ts src/features/threads/new-task-fleet-start.screen.test.tsx src/features/threads/new-task-fleet-attachments.test.ts`: PASS (11/11)
- `pnpm check:ratchets`: PASS (`rust-file-lines-over-1000`: 134/134, `host-core-src-lines`: 91485/91495, `phone-command-wiring`: 0/0, `device-action-and-frame-parity`: 0/0)
- `node scripts/check-discipline.ts origin/goat2 HEAD`: PASS (`discipline: 0 finding(s)`)
- **Independent Neon C-Gate Review**: 3 adversarial rounds (`NEEDS_FIX` -> 5 P1s fixed -> re-review caught 1 P0 deadlock + 2 P1s -> fixed + real-wiring integration test -> re-review caught 1 P1 sidecar epoch-fence skip -> fixed -> final verdict **`PASS`, 0 P0 / 0 P1**).

## 4. NOT RUN

- Live macOS / Xcode iOS Simulator (`apps/mobile-ios`, `apps/mobile` Release Hermes build + screenshot proof) and physical iPhone / `agent-iphone` live sidecar walks for `#6591`, `#6686`, `#6590`, `#6588`, `#6587` (this host is Linux x86_64 without macOS/Xcode/iOS Simulator or physical devices attached).
- Live Android emulator ADB teardown/re-open E2E walk for `#6793` (covered hermetically via `DeviceService` + `spawn_device_event_watcher` + `Goat2PhoneEngine` + `HostPhoneAccessPolicy` + mock UDS sidecar).
- Full workspace/crate test suites (deferred to GitHub PR CI per Focused Local Tests directive).

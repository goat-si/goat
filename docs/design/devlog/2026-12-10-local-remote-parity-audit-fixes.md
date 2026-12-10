# Local-vs-Remote Control Parity Audit & Fixes (`2026-12-10`)

- **Base commit:** `3aaaf1a367f` (`origin/goat2`)
- **Branch:** `goat2_local-remote-parity-audit-fixes`
- **Work Class:** `C3` (cross-boundary parity across `@goat2/contracts-rs`, `@goat2/client`, `apps/web`, `crates/goat2-contracts`, `crates/goat2-host-ws`, `crates/goat2-host-peer`, `crates/goat2-host-device`; zero net lines added to `crates/goat2-host-core/src/`)
- **Strict Non-Overlap Exclusions:** `RemoteBrowserLiveView.tsx`, `Goat2BrowserHost.tsx`, `apps/desktop/src/browser/Input.ts`, `apps/browser-helper/`, `crates/goat2-engine-acp/`, `packages/v1/`, `apps/mobile/`, `apps/engine-helper/`, `apps/speech-helper/`.

## 4-Layer Vertical Wiring Plan

| Layer | Scope & Ownership |
|---|---|
| **1. Core / Pure Logic** | `@goat2/client` (`commandDispatch.ts`, `frameRouter.ts`, `terminalLifecycle.ts`, `settingsCommands.ts`, `hostClient/*`), `crates/goat2-host-peer` (`rpc.rs` `artifact_set_pinned`), `crates/goat2-host-device` (`phone_relay.rs` `note_human_device_input`), `crates/goat2-host-ws` (`remote_panel/stream.rs`, `remote_panel/stream/panel_stream.rs`, `peer/panel.rs`, `peer/panel_stream.rs`, `peer/preview_viewers.rs`) |
| **2. Contracts** | `crates/goat2-contracts` (`HostFrame::LiveViewControlChanged` optional `machine: Option<MachineRef>` + regenerated TS/schema), `packages/contracts-rs/src/remoteThreadOps.ts` (`mcp_app_request` owner-routed via `remoteProjects`) |
| **3. UI / Client Surfaces** | Hosted Web Attachments (`hostedPenTransport.ts`, `attachments.ts`, `attachmentUploadQueue.ts`, `assetUrl.ts`, `assetUrls.ts`, `longLivedAssetUrls.ts`, `state/assets.ts`); Terminal & Mux (`threadTerminals.ts`, `state/terminal.ts`, `MuxStage.tsx`, `useMainComposerBridge.tsx`, `projectScripts.tsx`, `useThreadMux.tsx`, `useMuxTerminals.tsx`); CUA & Phone Live View (`PreviewSessionPicture.tsx`, `PreviewSessionStack.tsx`, `V1DeviceTab.tsx`, `RemoteDeviceView.tsx`, 9-locale `deviceUi.json`); Settings & Bot Inspector (`GlobalInstructionsCard.tsx`, `NotificationsPage.tsx`, `settingsScope.tsx`, `Workspace.tsx`, `BotInspector.tsx`, `BotLibrary.tsx`, `BotsChannelsSettingsPage.tsx`, `SecuritySystemSettingsPage.tsx`, `ProjectsGitSettingsPage.tsx`, `AddProjectCard.tsx`, `SourceControlSettingsPage.tsx`, `useHostProjects.ts`, `ComputerUseAllowedAppsCard.tsx`, `ComputerUseSettingsPage.tsx`, `MemorySettingsPage.tsx`, `ProviderDetail.tsx`, `AgentDetail.tsx`); Files / Branch / Skills (`branchDelete.tsx`, `ChatMarkdown.tsx`, `chatMarkdownFileLinks.ts`, `editorPreferences.ts`, `DiffPanel.tsx`, `BotChat.tsx`, `threadMenu.ts`, `useComposerSkillSources.ts`, `composerSkillCatalogFeed.ts`) |
| **4. Verification & Hygiene** | RED-first Vitest & Rust unit tests; 9-locale `pnpm check:i18n`; `pnpm -r typecheck`; `pnpm check:ratchets`; `python3 scripts/v1-lift.py --check`; `node scripts/check-discipline.ts origin/goat2 HEAD`; `cargo fmt`/`clippy -D warnings`/`cargo test` on touched crates; 2-round independent `gemini-4-neon` (`high`) review (`VERDICT: ZERO P0/P1`). |

## Consolidated Local-vs-Remote Parity Audit Matrix

### Cycle 0 — Hosted Web File & Image Attachments (`3c695fefa87`, refined in `4c8e4ffdf15`)
| ID | Severity | Gap | Primary Files | Status |
|---|---|---|---|---|
| H-1 | **P0** | Hosted web (`nightly.app.trygoat.ai`) rejected pasted/dropped/attached screenshots & files with `"This server does not support file attachments."` because `uploadHttpBase` was `null` despite `hostedHttp()` E2EE Pen HTTP tunnel (`http://goat2.pen`) being open; relative `/api/assets/...` URLs also resolved to the static hosted origin (404) | `apps/web/src/hosted/hostedPenTransport.ts`, `apps/web/src/v1/seam/state/attachments.ts`, `apps/web/src/v1/lib/attachmentUploadQueue.ts`, `apps/web/src/v1/seam/goat2/timeline/assetUrl.ts`, `apps/web/src/v1/seam/assets/{assetUrls.ts,longLivedAssetUrls.ts}`, `apps/web/src/v1/seam/state/assets.ts` | **Fixed** (uploads via `hostedHttp().fetch` with `Uint8Array` body; `/api/assets/...` fetched over Pen into `blob:` URLs with active-MIME coercion to `application/octet-stream` and `URL.revokeObjectURL` lifecycle cleanup) |

### Cycle 1 — Remote Terminal & Multiplexer (`081f4f58778`, refined in `c3dc44e3fe9`, `4c8e4ffdf15`)
| ID | Severity | Gap | Primary Files | Status |
|---|---|---|---|---|
| T-1 | **P0** | Cross-machine `t1` terminal ID collision: `resolveTerminalScope` fell through on explicit local scopes to remote watches; `terminalScopes`/input/resize/error notice keyed by bare `terminalId` | `packages/goat2-client/src/commandDispatch.ts`, `workspaceCommands.ts`, `hostClient/{commands,workspace,frames}.ts` | **Fixed** |
| T-2 | **P0** | Cold-start / reload race: `ThreadTerminals.start()` fired remote `terminal_list` before `host_status` delivered `remotePanels: true`, sticking restored remote panes on `remote_outdated` | `apps/web/src/v1/seam/state/threadTerminals.ts` | **Fixed** |
| T-3 | **P1** | Pen 2 stream drop (`remote_unreachable`) stranded pane in `exited_error` with no auto-reconnect; `MuxStage` unmounted offline terminal pane destroying frozen scrollback | `apps/web/src/v1/seam/state/terminal.ts`, `packages/goat2-client/src/terminalLifecycle.ts`, `apps/web/src/mux/MuxStage.tsx` | **Fixed** |
| T-4 | **P1** | `useMainComposerBridge` published under raw `card.id` instead of `threadKey`, breaking terminal "Add to chat" & drawer-close focus restore on all remote threads | `apps/web/src/threads/thread-mode/useMainComposerBridge.tsx`, `useThreadMux.tsx`, `useMuxTerminals.tsx`, `V1PullRequestDetailSurface.tsx` | **Fixed** |
| T-5 | **P1** | `!card.machine` guard in `useThreadTerminalCwd` blocked remote project-root terminals; remote split after `cd` outside workspace failed instead of falling back to `cwd: null`; misplaced `preview_subs.connection_room` cap check on `SubscribeTerminal` | `apps/web/src/v1/seam/goat2/terminal/projectScripts.tsx`, `useMuxTerminals.tsx`, `crates/goat2-host-ws/src/ws/peer/{panel_stream.rs,preview_viewers.rs}` | **Fixed** |
| T-6 | **P1** | Sending-host remote terminal input queue dropped chunks without stop-on-overflow latch (`INPUT_OVERFLOW`) and dropped `Resize`; peer gate suppressed `Resize` on overflow | `crates/goat2-host-ws/src/ws/remote_panel/{stream.rs,stream/panel_stream.rs,stream/tests.rs}`, `crates/goat2-host-ws/src/ws/peer/panel.rs` | **Fixed** |

### Cycle 2 — Remote Desktop CUA & Phone Live View / Take Control (`516a553c5f3`, refined in `c3dc44e3fe9`, `4c8e4ffdf15`)
| ID | Severity | Gap | Primary Files | Status |
|---|---|---|---|---|
| C-1 | **P0** | `LiveViewControlState.threadId` returned/pushed raw without `machine`, while web UI stored/looked up by machine-scoped `threadKey` -> remote desktop Take Control & Input broken | `crates/goat2-contracts/src/subscribe/host_frame_vcs_runtime.rs`, `packages/contracts-rs/{schema,src/generated}/HostFrame.*`, `crates/goat2-host-ws/src/ws/{live_view_control.rs,remote_panel/stream/panel_stream.rs}`, `packages/goat2-client/src/{frameRouter.ts,hostClient/watches.ts}` | **Fixed** |
| C-2 | **P1** | Card-level "Take over" `!card.machine` guard forced remote machine-wide hard stop instead of SOFT_PAUSE; remote card never entered paused/Resume; "Resume" called local host | `apps/web/src/v1/seam/goat2/preview-sessions/PreviewSessionStack.tsx` | **Fixed** |
| C-3 | **P1/P2** | `PreviewSessionPicture`: omitted `machine` on `liveTarget`, skipped `liveFrame.viewportWidth` fallback, flooded 64-slot Pen 2 queue on desktop `pointermove`, lacked `onPaste`/IME `Text` + `onContextMenu` preventDefault + error surfacing | `apps/web/src/v1/seam/goat2/preview-sessions/PreviewSessionPicture.tsx` | **Fixed** |
| P-1 | **P0** | `RemoteDeviceView` was status-only despite Pen 2 `phoneFrame`/`phoneInput` relay already built; `V1DeviceTab` passed scoped `threadKey` instead of raw `threadId`; `phone_relay.rs` never called `note_human_device_input` | `apps/web/src/v1/seam/goat2/device/{V1DeviceTab.tsx,RemoteDeviceView.tsx,RemoteDeviceView.test.tsx}`, `apps/web/src/i18n/translations/*/deviceUi.json`, `crates/goat2-host-device/src/device/phone_relay.rs` | **Fixed** (fail-closed on `secureScreen` and on frame errors) |

### Cycle 3 — Silent Wrong-Machine Settings & Remote Bot Inspector (`27289e5cf06`, refined in `c3dc44e3fe9`, `4c8e4ffdf15`)
| ID | Severity | Gap | Primary Files | Status |
|---|---|---|---|---|
| S-1 | **P0** | `GlobalInstructionsCard` ignored `useSettingsMachineScope()` and silently read/overwrote LOCAL `MEMORY.md` under remote scope | `apps/web/src/settings/general/GlobalInstructionsCard.tsx`, `SettingsRemoteParity.test.tsx` | **Fixed** |
| S-2 | **P0** | `NotificationsSettingsMain` was marked device-only and silently mutated LOCAL host notification settings | `apps/web/src/settings/{NotificationsPage.tsx,settingsScope.tsx}`, `SettingsRemoteParity.test.tsx` | **Fixed** (fails closed on `loading`/`unavailable`) |
| S-3 | **P0** | Remote `BotInspector` and `<BotChat>` dropped `scopeMachine` on Settings navigation (opening LOCAL main bot/provider); `BotLibrary` hardcoded local-only artifact scope | `apps/web/src/app/Workspace.tsx`, `apps/web/src/bot-home/{BotInspector.tsx,BotLibrary.tsx}` | **Fixed** |
| S-4 | **P0** | `ProjectsGitSettingsPage` + `AddProjectCard` ignored `useSettingsMachineScope()` and silently listed/browsed/added LOCAL projects under remote scope | `apps/web/src/host/useHostProjects.ts`, `apps/web/src/settings/{ProjectsGitSettingsPage.tsx,SourceControlSettingsPage.tsx,projects/AddProjectCard.tsx,projects/projectHelpers.ts}` | **Fixed** |
| S-5 | **P1** | `BotsChannelsSettingsPage` and `SecuritySystemSettingsPage` never mounted `<SettingsScopeSentence />`; remote main bot lookup used bare `sessionThreadId` and leaked local `useWelcomeBotModel` | `apps/web/src/settings/{BotsChannelsSettingsPage.tsx,SecuritySystemSettingsPage.tsx}` | **Fixed** |
| S-6 | **P1/P2** | Broken "Open thread" links on remote scope (`ComputerUseAllowedAppsCard`, `MemorySettingsPage`); `AgentDetail` CUA settings link omitted `scopeMachine`; `ComputerUseSettingsPage` local bridge leak; `ProviderDetail` hardcoded "This Mac" | `apps/web/src/settings/{ComputerUseAllowedAppsCard.tsx,ComputerUseSettingsPage.tsx,MemorySettingsPage.tsx}`, `apps/web/src/agents/AgentDetail.tsx`, `apps/web/src/providers/ProviderDetail.tsx` | **Fixed** |

### Cycle 4 — Files, Branch, Workspace, MCP Apps & Protocol Fixes (`91b5431b961`, `516a553c5f3`, refined in `c3dc44e3fe9`, `4c8e4ffdf15`)
| ID | Severity | Gap | Primary Files | Status |
|---|---|---|---|---|
| F-1 | **P1** | Command Palette "Delete branch…" omitted `threadId` in `listGoat2Refs` (listed LOCAL branches, deleted on REMOTE machine!) | `apps/web/src/v1/seam/goat2/palette/{branchDelete.tsx,branchDelete.test.tsx}` | **Fixed** |
| F-2 | **P1** | `V1ThreadDetailsPopover` hides interactive `BranchToolbar` on remote threads | `apps/web/src/v1/seam/goat2/details/V1ThreadDetailsPopover.tsx` | **Deferred** (`BranchToolbarBranchSelector` reads `useProject` from local project store, and `remoteVersionControl.test.tsx` explicitly expects `[data-thread-details-branch]`; needs remote project store hydration in follow-up) |
| F-3 | **P1** | `ChatMarkdown` file-link basename lookup omitted `threadId` and hit LOCAL host | `apps/web/src/v1/components/ChatMarkdown.tsx`, `apps/web/src/v1/seam/components/{chatMarkdownFileLinks.ts,chatMarkdownFileLinks.test.ts}`, `scripts/v1-lift.d/markdown.txt` | **Fixed** |
| F-4 | **P1** | Unguarded local Electron `openInEditor`/`revealInFinder`/`.app` launch on remote paths (`ChatMarkdown`, `DiffPanel`, `editorPreferences`; `v1ShortcutsDispatch` already guarded) | `apps/web/src/v1/seam/{editorPreferences.ts,fileContextMenu.test.ts}`, `apps/web/src/v1/components/{ChatMarkdown.tsx,DiffPanel.tsx}`, `scripts/v1-lift.d/{markdown.txt,diff.txt}` | **Fixed** |
| F-5 | **P1** | `BotChat.tsx` passed remote `providerCwd` to local `useV1ProviderCommands`; `useComposerSkillSources` & `HostClientSettings.listComposerSkills` dropped `machine` on new remote threads | `apps/web/src/app/BotChat.tsx`, `apps/web/src/v1/seam/goat2/{composer/useComposerSkillSources.ts,composerSkillCatalogFeed.ts,composer/composerRemoteSkills.test.tsx}`, `packages/goat2-client/src/{settingsCommands.ts,hostClient/settings.ts,hostClient/threads.ts}`, `apps/web/src/host/fake-host/scenes.ts` | **Fixed** (gated on `remoteSkillsMcp` for threadless new remote threads vs `remoteSkills` for started remote threads) |
| F-6 | **P1** | Sidebar "Find in thread" dispatched bare `card.id` instead of `threadKey(card.id, card.machine)` | `apps/web/src/v1/seam/goat2/sidebar/{threadMenu.ts,threadMenu.test.ts}` | **Fixed** |
| F-7 | **P1** | Stale client-side block on `mcp_app_request` (`remoteThreadOps.ts`) despite Pen 2 relay & integration test already landed | `packages/contracts-rs/src/remoteThreadOps.ts`, `apps/web/src/host/remoteThreadOps.test.ts` | **Fixed** |
| F-8 | **P1** | `artifact_set_pinned` forwarded by `thread_commands.rs:71` but omitted from `deserialize_ui_thread_control` in `rpc.rs` | `crates/goat2-host-peer/src/rpc.rs` | **Fixed** |
| F-9 | **P2** | `V1GitActionsControl` gates PR base picker on remote fork capability | `apps/web/src/v1/seam/goat2/forge/V1GitActionsControl.tsx` | **Deferred** (`PrBasePicker.browser.test.tsx` tests peer capability gating via `machineNewThreadOptions`; requires adding a peer `prBaseSelection` flag to `machine_new_thread_options` so old peers don't silently ignore `prBaseBranch`) |

### Tracked Follow-Ups (Require New Host/Pen 2 RPC Surfaces — Out of Scope for Zero-`host-core` Growth PR)
- New remote thread `start_thread` with attachments & `contextRecords` (`UiStartRequest` + staged draft forwarding in `goat2-host-core`).
- Remote HTML artifact `goat.storage` persistence bridge over Pen 2.
- Remote `update_project` / `delete_project` / `clone_project` / `cancel_project_clone` over Pen 2 (`UiProjects`) + unlocking remote project scripts CRUD & "Project settings" context menu.
- Remote `list_delete_receipts` / `restore_deleted_thread` / `purge_delete_receipt` (Archived & Recently Deleted Undo across machines).
- Remote Routines / Schedules UI (`list/create/update/delete/run_scheduled_task` over `UiSettings`), Pulls Mode remote host filter, Storage worktree inventory & disk breakdown, Usage tokens/cost ledger, Remote HTTP MCP OAuth, Remote thread history search (`search_threads`), Remote physical Android input + Korean/IME `PhoneRelayInput::Text` + device lifecycle RPCs, and Host MCP catalog `hostRoutable` expansion.

## Verification & Review Receipts

- **Commits:** `3c695fefa87` (Cycle 0), `081f4f58778` (Cycle 1), `516a553c5f3` (Cycle 2), `27289e5cf06` (Cycle 3), `91b5431b961` (Cycle 4), `c3dc44e3fe9` (gates/polish), `4c8e4ffdf15` (Round 1 review fixes).
- **Independent Review (`antigravity` / `gemini-4-neon`, `thought_level: high`):**
  - Round 1: 7 P1, 2 P2, 3 P3 findings — all 7 P1 and 4 P2/P3 code items fixed in `4c8e4ffdf15` with added regression tests (`RemoteDeviceView.test.tsx`, `assetUrl.test.ts`, `remoteThreadOps.test.ts`).
  - Round 2: **`VERDICT: ZERO P0/P1`** (non-overlap, clean-room, and v1-lift verified).
- **Checks Passed on Exact Final Code:**
  - `scripts/disk-preflight.sh`: ok (753 GB free, kache 2.4.0 ok)
  - `pnpm -r typecheck`: exit 0 (all workspace packages + `@goat2/web` re-run after final edit: exit 0)
  - `pnpm check:ratchets`: exit 0 (all 39 ratchets pass; `react-compiler-bailouts: 0/0`, `react-effect-hooks: 141/141`, `manual-memo-hooks: 37/37`, `use-render-phase-calls: 35/35`, `v1-seam-pkg-v1-imports: 201/201`, `host-core-src-lines: 152076/152090`, `web-v1-lift-outward-imports: 0/0`)
  - `pnpm check:i18n`: exit 0 (9 languages, 8919 keys, 0 missing, 0 problems)
  - `python3 scripts/v1-lift.py --check`: exit 0 (1571 lifted, 228 bridges, 69 externals, 0 problems)
  - `node scripts/check-discipline.ts origin/goat2 HEAD`: exit 0 (0 findings)
  - `cargo fmt --check`: exit 0
  - `cargo clippy -p goat2-contracts -p goat2-host-peer -p goat2-host-device -p goat2-host-ws --all-targets -- -D warnings`: exit 0
  - `cargo test -p goat2-contracts --test generated --test preview_frames_contract`: 10/10 passed
  - `cargo test -p goat2-host-peer --lib`: 59/59 passed
  - `cargo test -p goat2-host-ws --lib`: 292/292 passed
  - `cargo test -p goat2-host-device --lib -- phone_relay`: 6/6 passed (`phone_relay` + `physical_ios_wiring_tests`)
  - `pnpm --filter @goat2/client test`: 105 files / 908 tests passed
  - Affected `@goat2/web` Vitest suites: `attachmentUploadQueue.test.ts`, `assetUrl.test.ts`, `HostedLiveAuth.test.tsx`, `HostedSecurity.test.ts`, `terminal.test.ts`, `threadTerminals.test.ts`, `MuxStage`/`useMuxTerminals`/`TerminalPaneChrome`/`terminalContextInsert`, `RemoteDeviceView.test.tsx`, `preview-sessions/*` (25 files / 172 tests incl. browser tests), `SettingsRemoteParity.test.tsx`, `GlobalInstructionsCard.test.tsx`, `BotsChannelsRemote.test.tsx`, `SecuritySystemRemote.test.tsx`, `SourceControlRemote.test.tsx`, `ComputerUseRemote.test.tsx`, `SettingsScope.pages.test.tsx`, `settingsScope.switchedOff.test.tsx`, `BotInspector.test.tsx`, `BotLibrary.test.tsx`, `AddProjectCard.test.tsx`, `ProjectsSettingsPage.test.{ts,tsx}`, `ProvidersMode.remoteScope.test.tsx`, `GeneralSettingsPage.test.tsx`, `remoteThreadOps.test.ts`, `chatMarkdownFileLinks.test.ts`, `fileContextMenu.test.ts`, `composerRemoteSkills.test.tsx`, `branchDelete.test.tsx` (incl. `unit-compiled`), `threadMenu.test.ts` — all passed.
- **NOT RUN:**
  - `cargo test --workspace` (scoped to touched crates `goat2-contracts`, `goat2-host-peer`, `goat2-host-device`, `goat2-host-ws`; 2 pre-existing unrelated `goat2-host-device` `physical_ios::native_*` tests fail in `NativeRustIosBackend` without touching `phone_relay.rs`).
  - Full `apps/web` 1,012-file Vitest run and live two-machine Pen 2 / `nightly.app.trygoat.ai` browser dogfooding.
